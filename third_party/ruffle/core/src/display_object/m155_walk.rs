//! WiiFlash Mission 155 (A1): enter_frame / construct_frame / run_frame_scripts walks that skip quiet subtrees.
//!
//! For each phase a display object has a CLEAN bit (DisplayObjectFlags::M155_*). CLEAN means: running the phase on this
//! object would change nothing and run nothing, and the same holds for everything below it. New objects are not clean.
//! Invariant: an object that is not clean has no clean ancestor (`mark` clears the ancestors' bits too, and stops at the
//! first one already cleared). The bit is set only here, after the phase ran on the object, from the object's present
//! state (`quiet_self`) and its children's bits.
//!
//! A container that is not clean also knows which children are not (`m155_only`): NONE, exactly one (its address, only
//! ever compared, never followed), LIST = up to 12 addresses (`m155_more`), or MANY = look at all of them. Levels keep
//! thousands of quiet children in one container and a frame jump moves one of them, so the usual walk compares the
//! addresses in the child list and touches only the children that have something to do.
use super::*;
use crate::context::UpdateContext;
use crate::display_object::container::TDisplayObjectContainer;
use crate::wiiflash_m155 as m;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Enter = 0,
    Construct = 1,
    Scripts = 2,
}
pub const PHASES: usize = 3;
/// `m155_only`: every child that is not clean is unknown / no child is.
pub const MANY: usize = 1;
const NONE: usize = 0;
const LIST: usize = 2;

/// Addresses of the children that are not clean (LIST).
#[derive(Default, Clone, Copy)]
pub struct Set {
    n: u8,
    /// one bit per address (`bloom`): most children fail this test and need no comparison
    bits: u32,
    a: [usize; 12],
}
#[inline(always)]
fn bloom(a: usize) -> u32 {
    1 << ((a >> 5) & 31)
}
impl Set {
    #[inline(always)]
    fn has(&self, a: usize) -> bool {
        self.bits & bloom(a) != 0 && self.a[..self.n as usize].contains(&a)
    }
    /// false = full
    fn add(&mut self, a: usize) -> bool {
        if self.has(a) {
            return true;
        }
        if self.n as usize == self.a.len() {
            return false;
        }
        self.a[self.n as usize] = a;
        self.n += 1;
        self.bits |= bloom(a);
        true
    }
    fn remove(&mut self, a: usize) {
        let n = self.n as usize;
        if let Some(i) = self.a[..n].iter().position(|x| *x == a) {
            self.a[i] = self.a[n - 1];
            self.n -= 1;
            self.bits = self.a[..n - 1].iter().fold(0, |b, x| b | bloom(*x));
        }
    }
}
pub type More = RefCell<Option<Box<[Set; PHASES]>>>;

impl Phase {
    #[inline(always)]
    fn bit(self) -> DisplayObjectFlags {
        match self {
            Phase::Enter => DisplayObjectFlags::M155_ENTER_CLEAN,
            Phase::Construct => DisplayObjectFlags::M155_CONSTRUCT_CLEAN,
            Phase::Scripts => DisplayObjectFlags::M155_SCRIPTS_CLEAN,
        }
    }
}

impl<'gc> DisplayObjectBase<'gc> {
    #[inline(always)]
    fn m155_clean(&self, p: Phase) -> bool {
        self.flags.get().contains(p.bit())
    }
    #[inline(always)]
    fn m155_addr(&self) -> usize {
        self as *const Self as usize
    }

    /// This object's own state changed so that phase `p` may have something to do.
    #[inline]
    pub(super) fn m155_mark(&self, p: Phase) {
        let f = self.flags.get();
        if !f.contains(p.bit()) {
            return;
        }
        self.flags.set(f - p.bit());
        self.m155_only[p as usize].set(NONE);
        self.m155_mark_parents(p);
    }

    /// Mission 155.1: this object lost its parent (or is new without one): the orphan sets must know it if it is pending.
    pub(super) fn m1551_is_root(&self) {
        for p in [Phase::Enter, Phase::Construct, Phase::Scripts] {
            if !self.m155_clean(p) {
                roots::add(p, self.m155_addr());
            }
        }
    }

    #[inline(never)]
    fn m155_mark_parents(&self, p: Phase) {
        let mut child = self.m155_addr();
        let mut parent = self.parent();
        while let Some(o) = parent {
            let base = o.base();
            let f = base.flags.get();
            let only = &base.m155_only[p as usize];
            if !f.contains(p.bit()) {
                base.m155_add(p, child);
                return;
            }
            base.flags.set(f - p.bit());
            only.set(child);
            child = base.m155_addr();
            parent = base.parent();
        }
        roots::add(p, child); // Mission 155.1: the topmost object just became pending
    }

    /// Child `a` is not clean.
    fn m155_add(&self, p: Phase, a: usize) {
        let only = &self.m155_only[p as usize];
        match only.get() {
            MANY => (),
            NONE => only.set(a),
            LIST => {
                if !self.m155_more.borrow_mut().as_mut().is_some_and(|m| m[p as usize].add(a)) {
                    only.set(MANY);
                }
            }
            x if x == a => (),
            x => {
                let mut more = self.m155_more.borrow_mut();
                let set = &mut more.get_or_insert_with(Default::default)[p as usize];
                *set = Set::default();
                set.add(x);
                set.add(a);
                only.set(LIST);
            }
        }
    }

    /// Child `a` is clean now.
    fn m155_drop(&self, p: Phase, a: usize) {
        let only = &self.m155_only[p as usize];
        match only.get() {
            LIST => {
                if let Some(m) = self.m155_more.borrow_mut().as_mut() {
                    m[p as usize].remove(a);
                    if m[p as usize].n == 0 {
                        only.set(NONE);
                    }
                }
            }
            x if x == a => only.set(NONE),
            _ => (),
        }
    }

    /// May child `a` be pending? (MANY: any)
    #[inline(always)]
    fn m155_has(&self, p: Phase, a: usize) -> bool {
        match self.m155_only[p as usize].get() {
            LIST => self.m155_more.borrow().as_ref().is_some_and(|m| m[p as usize].has(a)),
            MANY => true,
            x => x == a,
        }
    }

    /// Known pending children (None: MANY).
    fn m155_count(&self, p: Phase) -> Option<usize> {
        match self.m155_only[p as usize].get() {
            NONE => Some(0),
            MANY => None,
            LIST => self.m155_more.borrow().as_ref().map(|m| m[p as usize].n as usize),
            _ => Some(1),
        }
    }

    /// This object is now in its parent's child list: the parent must know what is pending here. (Everything else that
    /// happens to a child list needs nothing: a removed child leaves at most an address that is no longer found.)
    pub(super) fn m155_inserted(&self) {
        for p in [Phase::Enter, Phase::Construct, Phase::Scripts] {
            if !self.m155_clean(p) {
                self.m155_mark_parents(p);
            }
        }
    }

    /// `skip_next_enter_frame` was set: enter_frame hands it to every child.
    #[inline]
    fn m155_mark_skip(&self) {
        self.m155_mark(Phase::Enter);
        self.m155_only[Phase::Enter as usize].set(MANY);
    }

    /// The object got a new movie (its flags were reset, so its own bits are already cleared): the ancestors too.
    pub(super) fn m155_walk_reset(&self) {
        self.flags.set(self.flags.get() - Phase::Enter.bit() - Phase::Construct.bit() - Phase::Scripts.bit());
        for p in [Phase::Enter, Phase::Construct, Phase::Scripts] {
            self.m155_only[p as usize].set(MANY);
            self.m155_mark_parents(p);
        }
    }
}

impl<'gc> DisplayObjectBase<'gc> {
    pub fn set_skip_next_enter_frame(&self, skip: bool) {
        self.set_flag(DisplayObjectFlags::SKIP_NEXT_ENTER_FRAME, skip);
        if skip {
            self.m155_mark_skip();
        }
    }
}

/// Would phase `p` do nothing on `o` itself (children apart)?
fn quiet_self<'gc>(o: DisplayObject<'gc>, p: Phase) -> bool {
    match (o, p) {
        (DisplayObject::MovieClip(c), Phase::Enter) => c.m155_quiet_enter(),
        (DisplayObject::MovieClip(c), Phase::Construct) => c.m155_quiet_construct(),
        (DisplayObject::MovieClip(c), Phase::Scripts) => c.m155_quiet_scripts(),
        // its states are not in a render list and have their own order rules: always walked
        (DisplayObject::Avm2Button(_), _) => false,
        (DisplayObject::LoaderDisplay(_), Phase::Enter) => !o.base().should_skip_next_enter_frame(),
        (
            DisplayObject::EditText(_)
            | DisplayObject::Graphic(_)
            | DisplayObject::MorphShape(_)
            | DisplayObject::Text(_)
            | DisplayObject::Video(_),
            Phase::Construct,
        ) => !o.movie().is_action_script_3() || o.object2().is_some(),
        _ => true,
    }
}

/// After phase `p` ran on `o`: sets or clears its CLEAN bit.
fn settle<'gc>(o: DisplayObject<'gc>, p: Phase) {
    let base = o.base();
    let only = &base.m155_only[p as usize];
    if only.get() == MANY {
        only.set(NONE);
        if let Some(c) = o.as_container() {
            for x in c.raw_container().iter_render_list() {
                if !x.base().m155_clean(p) {
                    base.m155_add(p, x.as_ptr() as usize);
                    if only.get() == MANY {
                        break;
                    }
                }
            }
        }
    }
    if only.get() == NONE && quiet_self(o, p) {
        base.flags.set(base.flags.get() | p.bit());
    } else if only.get() == NONE {
        m::LOUD[p as usize].add(1);
    }
    // else: the bit is clear already (the phase only runs on objects that are not clean, and only this function sets it)
}

/// PC check of a skipped subtree.
#[cfg(not(target_os = "rvl-ios"))]
#[inline(never)]
fn verify<'gc>(o: DisplayObject<'gc>, p: Phase) {
    assert!(o.base().m155_clean(p), "m155: {p:?}: not clean below a clean object: {o:?}");
    assert!(quiet_self(o, p), "m155: {p:?}: skipped object has work: {o:?}");
    if let Some(c) = o.as_container() {
        let list = c.raw_container().m155_list();
        for x in list.iter() {
            verify(*x, p);
        }
    }
}
#[inline(always)]
fn check<'gc>(_o: DisplayObject<'gc>, _p: Phase) {
    #[cfg(not(target_os = "rvl-ios"))]
    if m::WALK_VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
        verify(_o, _p);
    }
}

/// Runs phase `p` on `o` unless it would do nothing.
#[inline]
fn visit<'gc>(o: DisplayObject<'gc>, p: Phase, context: &mut UpdateContext<'gc>) {
    let on = m::walk();
    if on && o.base().m155_clean(p) {
        m::SKIPPED.add(1);
        return check(o, p);
    }
    match p {
        Phase::Enter => o.enter_frame(context),
        Phase::Construct => o.construct_frame(context),
        Phase::Scripts => o.run_frame_scripts(context),
    }
    if on {
        m::WALKED.add(1);
        settle(o, p);
    }
}
pub fn enter<'gc>(o: DisplayObject<'gc>, context: &mut UpdateContext<'gc>) {
    visit(o, Phase::Enter, context)
}
pub fn construct<'gc>(o: DisplayObject<'gc>, context: &mut UpdateContext<'gc>) {
    visit(o, Phase::Construct, context)
}
pub fn scripts<'gc>(o: DisplayObject<'gc>, context: &mut UpdateContext<'gc>) {
    visit(o, Phase::Scripts, context)
}

/// The children a walk of `parent` has to visit, in render order (or reversed): every child of a snapshot of the list
/// (as `iter_render_list`), without those known to be clean. Whether a child is pending is decided when the iterator
/// reaches it, as `visit` does, so a child that becomes pending behind the walk's position is not visited and one
/// ahead of it is.
pub struct Pending<'gc> {
    base: Gc<'gc, DisplayObjectBase<'gc>>,
    list: Rc<Vec<DisplayObject<'gc>>>,
    p: Phase,
    rev: bool,
    /// next position, counted from the end when `rev`
    i: usize,
    /// the child just yielded
    last: Option<DisplayObject<'gc>>,
    /// yielded children that still have something to do
    busy: usize,
    on: bool,
}

pub fn pending<'gc>(parent: DisplayObject<'gc>, p: Phase, rev: bool) -> Option<Pending<'gc>> {
    let base = parent.base();
    let on = m::walk();
    let only = base.m155_only[p as usize].get();
    if on && only == NONE {
        #[cfg(not(target_os = "rvl-ios"))]
        if m::WALK_VERIFY.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(c) = parent.as_container()
        {
            let list = c.raw_container().m155_list();
            list.iter().for_each(|x| verify(*x, p));
        }
        return None;
    }
    let list = parent.as_container()?.raw_container().m155_list();
    if on {
        (if only == MANY { &m::FULL } else { &m::ONE })[p as usize].add(1);
    }
    Some(Pending { base, list, p, rev, i: 0, last: None, busy: 0, on })
}

impl<'gc> Iterator for Pending<'gc> {
    type Item = DisplayObject<'gc>;

    fn next(&mut self) -> Option<DisplayObject<'gc>> {
        let (n, p) = (self.list.len(), self.p);
        if !self.on {
            let o = self.list.get(if self.rev { n.wrapping_sub(1 + self.i) } else { self.i }).copied();
            self.i += 1;
            return o;
        }
        if let Some(o) = self.last.take() {
            if o.base().m155_clean(p) {
                self.base.m155_drop(p, o.as_ptr() as usize);
            } else {
                self.busy += 1;
            }
        }
        while self.i < n && self.base.m155_only[p as usize].get() != NONE {
            let o = self.list[if self.rev { n - 1 - self.i } else { self.i }];
            self.i += 1;
            let a = o.as_ptr() as usize;
            if !self.base.m155_has(p, a) {
                continue;
            }
            if o.base().m155_clean(p) {
                m::SKIPPED.add(1);
                check(o, p);
                self.base.m155_drop(p, a);
                continue;
            }
            self.last = Some(o);
            return Some(o);
        }
        // Someone known to be pending was not visited (removed from the list, or behind the position): `settle` looks
        if self.base.m155_count(p).is_some_and(|k| k != self.busy) {
            self.base.m155_only[p as usize].set(MANY);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        if m::WALK_VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
            for o in self.list.iter() {
                // (removed from this parent meanwhile: not this parent's business)
                if o.parent().is_some_and(|x| Gc::ptr_eq(x.base(), self.base))
                    && !self.base.m155_has(p, o.as_ptr() as usize)
                {
                    verify(*o, p);
                }
            }
        }
        None
    }
}

/// WiiFlash Mission 155.1 (E3): which ORPHANS (AVM2 objects without a parent, orphan_manager.rs) have something to do.
///
/// Games take what is off the screen out of the display list: Super Mario Crossover keeps about 1,500 such tiles, and
/// every gotoAndStop walked all of them three times (construct, scripts, list cleanup). As for the children of a
/// container, the pending orphans are now known by address, and the walks read only the address list.
///
/// Invariant per phase: every orphan in the list of the player `owner` that is not clean is in the set (or the state is
/// MANY = look at all of them). The sets may contain addresses that are in no list; addresses are only compared.
pub(crate) mod roots {
    use super::*;
    use crate::orphan_manager::OrphanManager;

    struct State {
        /// the orphan manager the sets belong to (address)
        owner: usize,
        many: [bool; PHASES],
        sets: [Set; PHASES],
        /// orphans added to a list so far
        added: u32,
        /// the list may contain entries that cleanup_dead_orphans removes
        stale: bool,
    }
    struct Shared(std::cell::UnsafeCell<State>);
    // SAFETY: only the player thread uses it, and no reference outlives a function of this module (none of them calls
    // out while holding one).
    unsafe impl Sync for Shared {}
    static STATE: Shared = Shared(std::cell::UnsafeCell::new(State {
        owner: 0,
        many: [true; PHASES],
        sets: [Set { n: 0, bits: 0, a: [0; 12] }; PHASES],
        added: 0,
        stale: true,
    }));
    #[inline(always)]
    fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
        // SAFETY: see `Shared`
        f(unsafe { &mut *STATE.0.get() })
    }

    #[inline]
    pub(super) fn add(p: Phase, a: usize) {
        with(|s| {
            if !s.many[p as usize] && !s.sets[p as usize].add(a) {
                s.many[p as usize] = true;
            }
        })
    }
    /// An object is in the orphan list now (or was already and is an orphan again).
    pub(crate) fn listed<'gc>(o: DisplayObject<'gc>) {
        with(|s| {
            s.added = s.added.wrapping_add(1);
            s.stale = true;
        });
        o.base().m1551_is_root();
    }
    /// Something that `cleanup_dead_orphans` looks at changed (a parent was set, the script flag changed, objects freed).
    #[inline(always)]
    pub(crate) fn stale() {
        with(|s| s.stale = true)
    }
    /// Does the list of `owner` need the cleanup? (then it is about to be done)
    pub(crate) fn take_stale(owner: usize) -> bool {
        with(|s| {
            let r = s.stale || s.owner != owner || !m::ORPHANS.load(std::sync::atomic::Ordering::Relaxed) || !m::walk();
            if s.owner == owner {
                s.stale = false;
            }
            r
        })
    }

    /// Runs phase `p` on the orphans that have something to do, in list order; whether an orphan has is decided when the
    /// walk reaches it, as before.
    pub(crate) fn walk<'gc>(p: Phase, context: &mut UpdateContext<'gc>) {
        if !m::walk() || !m::ORPHANS.load(std::sync::atomic::Ordering::Relaxed) {
            with(|s| s.owner = 0);
            return OrphanManager::each_orphan_obj(context, |o, context| visit(o, p, context));
        }
        let owner = context.orphan_manager.wiiflash_id();
        let k = p as usize;
        let (before, added) = with(|s| {
            if s.owner != owner {
                (s.owner, s.many, s.stale) = (owner, [true; PHASES], true);
            }
            (s.sets[k], s.added)
        });
        let many = with(|s| s.many[k]);
        if !many && before.n == 0 {
            m::ORPHAN_WALKS[0].add(1);
            return verify_all(p, context);
        }
        m::ORPHAN_WALKS[1 + many as usize].add(1);
        let list = context.orphan_manager.wiiflash_list();
        let mut met = 0u32;
        for w in list.iter() {
            let a = w.as_ptr() as usize;
            if !with(|s| s.many[k] || s.sets[k].has(a)) {
                continue;
            }
            if let Some(i) = before.a[..before.n as usize].iter().position(|x| *x == a) {
                met |= 1 << i;
            }
            let o = w.upgrade(context.gc()).filter(|o| o.parent().is_none());
            if let Some(o) = o {
                visit(o, p, context);
            }
            // not an orphan any more (it is added again if it becomes one), or nothing left to do
            if !o.is_some_and(|o| o.parent().is_none() && !o.base().m155_clean(p)) {
                with(|s| s.sets[k].remove(a));
            }
        }
        if with(|s| s.many[k]) {
            // look at the present list once and start a new set
            let list = context.orphan_manager.wiiflash_list();
            with(|s| (s.many[k], s.sets[k]) = (false, Set::default()));
            for w in list.iter() {
                if let Some(o) = w.upgrade(context.gc()).filter(|o| o.parent().is_none())
                    && !o.base().m155_clean(p)
                {
                    add(p, w.as_ptr() as usize);
                }
            }
        } else if with(|s| s.added) == added {
            // addresses that are in no list (the stage, objects never listed) must not fill the set
            for (i, a) in before.a[..before.n as usize].iter().enumerate() {
                if met & (1 << i) == 0 {
                    with(|s| s.sets[k].remove(*a));
                }
            }
        }
        verify_all(p, context);
    }

    /// PC check of the invariant and of every orphan not visited.
    #[inline(always)]
    fn verify_all<'gc>(_p: Phase, _context: &mut UpdateContext<'gc>) {
        #[cfg(not(target_os = "rvl-ios"))]
        if m::WALK_VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
            for w in _context.orphan_manager.wiiflash_list().iter() {
                if let Some(o) = w.upgrade(_context.gc()).filter(|o| o.parent().is_none())
                    && !with(|s| s.many[_p as usize] || s.sets[_p as usize].has(w.as_ptr() as usize))
                {
                    super::verify(o, _p);
                }
            }
        }
    }
}
