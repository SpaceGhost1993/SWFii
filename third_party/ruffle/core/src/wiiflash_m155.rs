//! WiiFlash Mission 155: switches and counters.
//!
//! A1 (quiet walks): every AVM2 `gotoAndStop`/`gotoAndPlay` runs a nested frame (frame_lifecycle::run_inner_goto_frame):
//! construct_frame and run_frame_scripts of the WHOLE stage and every orphan, although only the clip that moved usually
//! has anything to do. Each display object now remembers, per phase, "nothing to do here or below" (display_object/
//! m155_walk.rs); the walks skip such subtrees. The bit is cleared (with all ancestors') by every change of the state
//! the walks read, so what runs, and in which order, is unchanged.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Quiet walks (default on).
pub static WALK: AtomicBool = AtomicBool::new(true);
/// Mission 155.1: orphans (AVM2 objects without a parent) with nothing to do are not read by the walks either.
pub static ORPHANS: AtomicBool = AtomicBool::new(true);
/// Mission 155.1 (E4): one shared string per frame label name in currentLabels / currentScene (m1551-labels-off.txt).
pub static LABELS: AtomicBool = AtomicBool::new(true);
/// Mission 155.1 (E3): methods that only return a slot of their object are not called (m1551-fields-off.txt).
pub static FIELDS: AtomicBool = AtomicBool::new(true);
/// Mission 155.1 (E3): more combined ops (m1551-fuse-off.txt; read before any method is verified).
pub static FUSE: AtomicBool = AtomicBool::new(true);
pub fn fuse_1551() -> bool {
    FUSE.load(Relaxed) && fold()
}
/// Such calls (counted on the PC only).
pub static FIELD_CALLS: Stat = Stat::new();
/// Walks of the orphan list: nothing pending / known pending orphans / all looked at.
pub static ORPHAN_WALKS: [Stat; 3] = [const { Stat::new() }; 3];
/// PC check: every skipped subtree is walked read-only and must really be quiet (panics otherwise).
pub static WALK_VERIFY: AtomicBool = AtomicBool::new(false);
/// The frameConstructed/exitFrame/enterFrame/render event object is not created when no object ever listened to it.
pub static QUIET_EVENTS: AtomicBool = AtomicBool::new(true);

/// Branches on constants are removed from AVM2 code when a method is first used (optimizer/m155_clean.rs).
pub static FOLD: AtomicBool = AtomicBool::new(true);
pub fn fold() -> bool {
    FOLD.load(Relaxed)
}
/// Small bytecode methods run without an activation (avm2/m155_lean.rs).
pub static SMALL: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn small_calls() -> bool {
    #[cfg(not(target_os = "rvl-ios"))]
    if crate::wiiflash_profile::m125_ops::on() {
        return false; // the PC op histogram counts in the interpreter loop
    }
    SMALL.load(Relaxed)
}
/// Lean calls of small native methods (avm2/m155_native.rs).
pub static LEAN_NATIVE: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn lean_native() -> bool {
    LEAN_NATIVE.load(Relaxed)
}
/// D7: `is`/coerce answers per pair of classes, valid until the next collection.
pub static TYPES: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn type_cache() -> bool {
    TYPES.load(Relaxed)
}
const TYPES_N: usize = 256;
/// [class, tested class | answer (classes are at least 4-aligned)] and the collection count it belongs to, in one array.
struct Types(std::cell::UnsafeCell<[(usize, usize); TYPES_N]>);
// SAFETY: only the player thread uses it (AVM2 runs there), and no reference outlives a call.
unsafe impl Sync for Types {}
static TYPE_TABLE: Types = Types(std::cell::UnsafeCell::new([(0, 0); TYPES_N]));
#[inline(always)]
fn types_at(a: usize, b: usize) -> usize {
    ((a >> 3) ^ (b >> 3).wrapping_mul(0x9E37) ^ (a >> 11)) & (TYPES_N - 1)
}
#[inline(always)]
pub fn types_get(a: usize, b: usize) -> Option<bool> {
    // SAFETY: see `Types`; the index is masked
    let e = unsafe { (*TYPE_TABLE.0.get())[types_at(a, b)] };
    (e.0 == a && e.1 & !1 == b).then_some(e.1 & 1 != 0)
}
#[inline(always)]
pub fn types_set(a: usize, b: usize, is: bool) {
    // SAFETY: see `Types`; the index is masked
    unsafe { (*TYPE_TABLE.0.get())[types_at(a, b)] = (a, b | is as usize) };
}
/// Before every step of the garbage collector: classes can be freed and their addresses reused.
pub fn before_collection() {
    // SAFETY: see `Types`
    unsafe { *TYPE_TABLE.0.get() = [(0, 0); TYPES_N] };
}
/// PC diagnostics: WIIFLASH_M155_SMALL_LOG prints every call that leaves m155_lean::run, and the methods it takes.
#[cfg(not(target_os = "rvl-ios"))]
pub fn small_log() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("WIIFLASH_M155_SMALL_LOG").is_some());
    *ON
}
#[inline(always)]
pub fn walk() -> bool {
    WALK.load(Relaxed)
}
#[inline(always)]
pub fn quiet_events() -> bool {
    QUIET_EVENTS.load(Relaxed)
}

/// Plain counter for the player thread (no atomic read-modify-write).
pub struct Stat(Cell<u32>);
// SAFETY: written by the player thread only; a reader on another thread sees a possibly old word (diagnostics).
unsafe impl Sync for Stat {}
impl Stat {
    pub const fn new() -> Self {
        Self(Cell::new(0))
    }
    #[inline(always)]
    pub fn add(&self, n: u32) {
        self.0.set(self.0.get().wrapping_add(n));
    }
    pub fn get(&self) -> u32 {
        self.0.get()
    }
}
/// Nested frames (gotos), objects walked, subtrees skipped, events not created.
pub static GOTOS: Stat = Stat::new();
pub static WALKED: Stat = Stat::new();
pub static SKIPPED: Stat = Stat::new();
/// Child lists walked: one known child / every child, per phase (enter, construct, scripts); objects never quiet.
pub static ONE: [Stat; 3] = [const { Stat::new() }; 3];
pub static FULL: [Stat; 3] = [const { Stat::new() }; 3];
pub static LOUD: [Stat; 3] = [const { Stat::new() }; 3];
pub static EVENTS_SAVED: Stat = Stat::new();
/// Methods with a branch on a constant, ops removed by m155_clean (over all methods, not executions).
pub static FOLD_METHODS: Stat = Stat::new();
pub static FOLD_OPS: Stat = Stat::new();
/// Calls of small bytecode methods done without an activation / handed to the interpreter on the way.
pub static SMALL_DONE: Stat = Stat::new();
pub static SMALL_LEFT: Stat = Stat::new();
pub static LEAN_CALLS: Stat = Stat::new();
/// ActionScript run inside `Player::render` (Event.RENDER after Stage.invalidate): times, microseconds.
pub static RENDER_EVENTS: Stat = Stat::new();
pub static RENDER_EVENT_US: Stat = Stat::new();

/// Status line for exports.
pub fn line() -> String {
    format!(
        "m155: constant branches folded {} ({} methods, {} ops removed) | small calls {} ({} without activation, {} went on in the interpreter) | lean native calls {} ({}) | field getters {} ({}) | quiet walks {} ({} gotos, {} objects walked, {} subtrees skipped; lists by one child {} {} {}, whole {} {} {}, still busy after a walk {} {} {}) | orphan lists {}: none pending {}, some {}, all read {} | events not created {} | Event.RENDER runs {} ({} ms of ActionScript inside render)",
        if fold() { "ON" } else { "off" },
        FOLD_METHODS.get(),
        FOLD_OPS.get(),
        if SMALL.load(Relaxed) { "ON" } else { "off" },
        SMALL_DONE.get(),
        SMALL_LEFT.get(),
        if lean_native() { "ON" } else { "off" },
        LEAN_CALLS.get(),
        if FIELDS.load(Relaxed) { "ON" } else { "off" },
        FIELD_CALLS.get(),
        if walk() { "ON" } else { "off" },
        GOTOS.get(),
        WALKED.get(),
        SKIPPED.get(),
        ONE[0].get(), ONE[1].get(), ONE[2].get(),
        FULL[0].get(), FULL[1].get(), FULL[2].get(),
        LOUD[0].get(), LOUD[1].get(), LOUD[2].get(),
        if ORPHANS.load(Relaxed) { "ON" } else { "off" },
        ORPHAN_WALKS[0].get(), ORPHAN_WALKS[1].get(), ORPHAN_WALKS[2].get(),
        EVENTS_SAVED.get(),
        RENDER_EVENTS.get(),
        RENDER_EVENT_US.get() / 1000
    )
}

// ---- Mission 155.1 (B2): buffers kept between calls for the length of a game. They were statics that were never freed: one
// small block of them in the freed heap of a game keeps up to 15 MB in pieces (Run 3's vertex list, Dolphin census).
pub struct Upload(pub std::cell::RefCell<Vec<u8>>);
// SAFETY: Stage3D uploads and `end_session` run on the player thread only
unsafe impl Sync for Upload {}
/// VertexBuffer3D.uploadFromVector's byte list (Mission 130 D4)
pub static M130_UPLOAD: Upload = Upload(std::cell::RefCell::new(Vec::new()));
type Fft = std::sync::Arc<dyn realfft::RealToComplex<f32>>;
static FFT: std::sync::Mutex<Option<Fft>> = std::sync::Mutex::new(None);
/// SoundMixer.computeSpectrum's transform, planned at its first use in a game
pub fn fft_2048() -> Fft {
    FFT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| realfft::RealFftPlanner::new().plan_fft_forward(2048)).clone()
}
/// The game is gone: frees both. Returns the bytes of the upload list.
pub fn end_session() -> usize {
    *FFT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    std::mem::take(&mut *M130_UPLOAD.0.borrow_mut()).capacity()
}
#[cfg(test)]
mod m1551_tests {
    #[test]
    fn m1551_session_buffers_freed() {
        super::M130_UPLOAD.0.borrow_mut().reserve_exact(448);
        let a = super::fft_2048();
        assert!(std::sync::Arc::ptr_eq(&a, &super::fft_2048()));
        assert!(super::end_session() >= 448);
        assert_eq!(super::end_session(), 0);
        assert_eq!(std::sync::Arc::strong_count(&a), 1);
    }
}
