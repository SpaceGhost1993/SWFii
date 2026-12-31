//! Mission 9: bounded exclusive wall-clock accounting on the calling thread.
//! No locks, allocation, IO, or formatting in scopes. Disabled at runtime by
//! default; compile without wiiflash_profile for an instrumentation-free build.
use std::cell::RefCell;
use std::time::Instant;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
static ACTIVE_THREADS: AtomicUsize = AtomicUsize::new(0);
#[inline] fn active() -> bool { cfg!(feature="wiiflash_profile") && ACTIVE_THREADS.load(Relaxed) != 0 }
pub const N: usize = 29;
pub const NAMES: [&str; N] = ["tick other", "AVM1 bytecode+other", "AVM2 bytecode+native",
    "AVM1 timeline/events", "AVM2 phases/events", "action queue", "hover/drag+hit tests",
    "GC debt", "timer dispatch", "preload", "shape reparse", "render preparation",
    "renderer submit", "input", "loader futures", "MovieClip.hitTest", "shape registration", "AVM1 native+coercion", "AVM1 function setup", "AVM1 scope resolution", "button membership",
    "op: stack and flow", "op: arithmetic", "op: GetVariable", "op: SetVariable", "op: GetMember", "op: SetMember", "op: call and return", "op: other"];
/// First of the sampled opcode-family buckets (Mission 19, detailed recording only).
pub const FAMILY: usize = 21;
pub const FAMILIES: usize = 8;
pub const TICK: usize = 0;
pub const AVM1: usize = 1;
pub const AVM2: usize = 2;
pub const TIMELINE1: usize = 3;
pub const TIMELINE2: usize = 4;
pub const ACTIONS: usize = 5;
pub const HOVER: usize = 6;
pub const GC: usize = 7;
pub const TIMERS: usize = 8;
pub const PRELOAD: usize = 9;
pub const SHAPE: usize = 10;
pub const PREPARE: usize = 11;
pub const SUBMIT: usize = 12;
pub const INPUT: usize = 13;
pub const LOADS: usize = 14;
pub const HIT: usize = 15;
pub const TESS: usize = 16;
pub const NATIVE:usize=17;pub const CALL_SETUP:usize=18;pub const RESOLVE:usize=19;pub const BUTTON:usize=20;
pub fn enabled()->bool {active()}

#[derive(Clone, Copy, Default)]
pub struct Bucket { pub ns: u64, pub calls: u64, pub worst_ns: u64 }
#[derive(Clone, Copy)]
pub struct Snapshot { pub buckets: [Bucket; N],
    pub frames: u64, pub clips: u64, pub hit_tests: u64, pub overflow: u64, pub button_checks:u64, pub handler_names:u64, pub gc_counts:[u64;8], pub gc_phases:[u64;4], pub setup_gc:[u64;2], pub string_sources:[u64;4], pub movie_paths:[u64;2] }
impl Snapshot {
    const fn empty() -> Self { Self { buckets: [Bucket { ns: 0, calls: 0, worst_ns: 0 }; N],
        frames: 0, clips: 0, hit_tests: 0, overflow: 0, button_checks:0, handler_names:0, gc_counts:[0;8], gc_phases:[0;4], setup_gc:[0;2], string_sources:[0;4], movie_paths:[0;2] } }
}
const DEPTH: usize = 64;
struct State { enabled: bool, depth: usize, children: [u64; DEPTH], data: Snapshot,
    /// Mission 64: opcode of a sampled opcode scope at each level (NO_OP otherwise), and per opcode
    /// [samples, exclusive ns, helper ns].
    op_tag: [u16; DEPTH], op_t: [[u64; 3]; 256] }
const NO_OP: u16 = 0xffff;
impl Drop for State { fn drop(&mut self) { if self.enabled { ACTIVE_THREADS.fetch_sub(1,Relaxed); } } }
thread_local! { static STATE: RefCell<State> = const { RefCell::new(State {
    enabled: false, depth: 0, children: [0; DEPTH], data: Snapshot::empty(), op_tag: [NO_OP; DEPTH], op_t: [[0; 3]; 256] }) }; }
/// Mission 155.1 (B2): the calling thread's state made now (it is 7.7 KiB from the plain heap, for the thread's whole life).
pub fn m1551_prewarm() { STATE.with(|s| { let _ = s.borrow().enabled; }) }
/// Mission 64: per opcode (samples, exclusive ns, helper ns) of the sampled opcode scopes since `hot_enable`.
pub fn op_times() -> Vec<(u8, u64, u64, u64)> {
    STATE.with(|s| { let s = s.borrow();
        (0..256).filter(|&i| s.op_t[i][0] != 0).map(|i| (i as u8, s.op_t[i][0], s.op_t[i][1], s.op_t[i][2])).collect() })
}
/// Call only between scopes. Disabling resets the window; mixer thread is separate.
pub fn enable(on: bool) {
    STATE.with(|s| { let mut s = s.borrow_mut(); assert_eq!(s.depth, 0);
        let on = on && cfg!(feature = "wiiflash_profile");
        if on != s.enabled { if on { ACTIVE_THREADS.fetch_add(1,Relaxed); } else { ACTIVE_THREADS.fetch_sub(1,Relaxed); } }
        s.enabled = on; s.data = Snapshot::empty(); });
}
pub fn snapshot(reset: bool) -> Snapshot { STATE.with(|s| { let mut s=s.borrow_mut();
    let d=s.data; if reset { assert_eq!(s.depth,0); s.data=Snapshot::empty(); } d }) }
/// Mission 146 (K): `st` = this thread's profiler state, taken by `scope_slow` (so `finish` needs no second thread-local
/// lookup: `__syscall_tls_get` was 3.7 % of the samples of a Record Performance profile on the Wii). The guard is
/// dropped on the thread that made it (it is neither Send nor Sync: raw pointer field), whose state outlives it.
pub struct Scope { start: Option<u64>, cat: usize, level: usize, prev: u8, op: u16, st: *const RefCell<State> }
/// Mission 105 switches (m105-off.txt = all off = M104): AVM1 changes (m105-avm1-off.txt) and the profiler clock
/// (m105-timer-off.txt): on the Wii, profile scopes read the PowerPC time base (libogc gettime, 60.75 MHz, converted by
/// multiply and shift) instead of Instant (clock_gettime: 64-bit software divisions per call, ~10% of a Record
/// Performance capture in Super Smash Flash). Timing only: no effect on the game.
pub static M105_AVM1: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M105_TIMER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
#[inline(always)]
pub fn m105_avm1() -> bool { M105_AVM1.load(Relaxed) }
/// Mission 105: child-name memo hits; PC verification (WIIFLASH_M105_VERIFY): every memo / length-checked lookup also
/// runs the original scan, and differences are counted (must stay 0).
/// Mission 105: child lists of this many children or more get the name filter (container.rs name_filter::min_children).
pub static M105_MIN_CHILDREN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(8);
pub static M105_MEMO_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M105_VERIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static M105_VERIFY_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M105_VERIFY_BAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(not(target_os = "rvl-ios"))]
#[inline]
pub fn m105_verify(scan: impl FnOnce() -> Option<usize>, got: Option<usize>) {
    if M105_VERIFY.load(Relaxed) {
        M105_VERIFY_N.fetch_add(1, Relaxed);
        if scan() != got { M105_VERIFY_BAD.fetch_add(1, Relaxed); }
    }
}
/// Nanoseconds from a fixed origin, for profile-scope differences only.
#[inline]
pub fn scope_now_ns() -> u64 {
    #[cfg(target_os = "rvl-ios")]
    if M105_TIMER.load(Relaxed) {
        unsafe extern "C" { fn wiiflash_m105_timebase() -> u64; } // host.c (libogc gettime)
        let t = unsafe { wiiflash_m105_timebase() };
        // 1e9 / 60.75e6 = 16.4609 ns per tick = 16 + 118/256 (error 0.0003%)
        return t.wrapping_mul(16).wrapping_add(t.wrapping_mul(118) >> 8);
    }
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_nanos() as u64
}
/// Mission #11 freeze diagnostics: innermost profiler category currently entered
/// (255 = none), maintained even when profiling is off; read by the Wii watchdog.
pub static CURRENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(255);
#[inline(always)]
pub fn scope(cat: usize) -> Scope { scope_op(cat, NO_OP) }
/// Mission 115 (O2.c, m115-tick-off.txt = Mission 114): profile scopes with profiling off cost one byte load + store
/// + one load and branch, inlined at each site. Mission 114 called an out-of-line scope_op (6 registers saved) whose
/// CURRENT.swap is a lwarx/stwcx. loop on the Wii (a byte inside a word). CURRENT is a diagnostic for the watchdog,
/// written by the Ruffle thread; a plain load + store gives the watchdog the same value.
pub static M115_SCOPE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
#[inline(always)]
fn scope_op(cat: usize, op: u16) -> Scope {
    if M115_SCOPE.load(Relaxed) {
        let prev = CURRENT.load(Relaxed);
        CURRENT.store(cat as u8, Relaxed);
        if !active() { return Scope { start: None, cat, level: 0, prev, op, st: std::ptr::null() }; }
        return scope_slow(cat, op, prev);
    }
    scope_op_m114(cat, op)
}
#[inline(never)]
fn scope_op_m114(cat: usize, op: u16) -> Scope {
    let prev = CURRENT.swap(cat as u8, Relaxed);
    if !active() { return Scope { start: None, cat, level: 0, prev, op, st: std::ptr::null() }; }
    scope_slow(cat, op, prev)
}
#[cold]
#[inline(never)]
fn scope_slow(cat: usize, op: u16, prev: u8) -> Scope {
    let (level, st) = STATE.with(|cell| { let st = cell as *const RefCell<State>; let mut s=cell.borrow_mut();
        if !s.enabled { return (None, st); }
        if s.depth == DEPTH { s.data.overflow+=1; return (None, st); }
        let n=s.depth; s.depth+=1; s.children[n]=0; s.op_tag[n]=op; (Some(n), st) });
    Scope { start: level.map(|_| scope_now_ns()), cat, level: level.unwrap_or(0), prev, op, st }
}
impl Drop for Scope {
    #[inline(always)]
    fn drop(&mut self) {
        CURRENT.store(self.prev, Relaxed);
        if let Some(start)=self.start { self.finish(start); }
    }
}
impl Scope {
    /// Mission 115: the profiling-on part of Drop, out of line (the profiling-off drop is one store and a branch).
    #[cold]
    #[inline(never)]
    fn finish(&mut self, start: u64) {
        { let elapsed=scope_now_ns().saturating_sub(start);
            // SAFETY: `st` is this thread's STATE (set by scope_slow on this thread; `start` is Some only then).
            let cell: &RefCell<State> = unsafe { &*self.st };
            (|s: &RefCell<State>| { let mut s=s.borrow_mut(); s.depth-=1;
                debug_assert_eq!(s.depth,self.level);
                let own=elapsed.saturating_sub(s.children[self.level]);
                let b=&mut s.data.buckets[self.cat]; b.ns=b.ns.saturating_add(own);
                b.calls+=1; b.worst_ns=b.worst_ns.max(own);
                if self.op != NO_OP { let t=&mut s.op_t[self.op as usize & 255]; t[0]+=1; t[1]=t[1].saturating_add(own); }
                if self.level>0 { s.children[self.level-1]=s.children[self.level-1].saturating_add(elapsed);
                    let parent=s.op_tag[self.level-1];
                    if parent != NO_OP && matches!(self.cat, NATIVE | CALL_SETUP | RESOLVE) {
                        let t=&mut s.op_t[parent as usize & 255]; t[2]=t[2].saturating_add(elapsed); } }
            })(cell);
        }
    }
}
// Mission 19: detailed AVM1 counters. Off unless a detailed recording is running: every
// site is then one relaxed load and a branch. Only the Ruffle thread writes them, so a plain
// load and store is enough (and has no 64-bit or atomic-add cost on the Wii's CPU).
use std::sync::atomic::{AtomicBool, AtomicU32};
static HOT_ON: AtomicBool = AtomicBool::new(false);
/// Mission 32, PC only (feature wiiflash_verify_hits): every shape hit-test node also runs the
/// original `world_bounds(..).contains(..)` and `local_to_global_matrix()` and counts disagreements.
/// Not compiled into the Wii build.
#[cfg(feature = "wiiflash_verify_hits")]
pub mod hitverify {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub const NAMES: [&str; 3] = ["nodes checked", "bounds test differs", "matrix differs"];
    static C: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    pub fn check(bounds_same: bool, matrix_same: bool) {
        C[0].fetch_add(1, Relaxed);
        if !bounds_same { C[1].fetch_add(1, Relaxed); }
        if !matrix_same { C[2].fetch_add(1, Relaxed); }
    }
    pub fn take() -> [u64; 3] { core::array::from_fn(|i| C[i].swap(0, Relaxed)) }
}
/// Mission 36: one-lookup fast path in AVM1 `Scope::resolve`. On by default (also on the Wii);
/// the PC runner can turn it off (WIIFLASH_M36_OFF) for A/B runs inside one binary.
static M36_SCOPE_FAST: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn m36_scope_fast() -> bool { M36_SCOPE_FAST.load(Relaxed) }
/// WiiFlash Mission 63: GetMember without throw-away strings/objects (true = on; sd:/wiiflash/m63-off.txt = M62).
static M63_FAST: AtomicBool = AtomicBool::new(true);
#[inline] pub fn m63_fast() -> bool { M63_FAST.load(Relaxed) }
pub fn set_m63_fast(on: bool) { M63_FAST.store(on, Relaxed); }
/// WiiFlash Mission 66: cheaper action dispatch and Push (true = on; sd:/wiiflash/m66-off.txt = M65 code paths).
static M66_FAST: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m66_fast() -> bool { M66_FAST.load(Relaxed) }
pub fn set_m66_fast(on: bool) { M66_FAST.store(on, Relaxed); m74_update(); }
/// WiiFlash Mission 67: identity lookup cache for case-sensitive property lookups (true = on; sd:/wiiflash/m67-off.txt = M66).
static M67_FAST: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m67_fast() -> bool { M67_FAST.load(Relaxed) }
pub fn set_m67_fast(on: bool) { M67_FAST.store(on, Relaxed); }
/// WiiFlash Mission 68: memoised property-name hashes (true = on; sd:/wiiflash/m68-off.txt = M67).
static M68_FAST: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m68_fast() -> bool { M68_FAST.load(Relaxed) }
pub fn set_m68_fast(on: bool) { M68_FAST.store(on, Relaxed); }
/// WiiFlash Mission 69: GetMember in one function (`Object::wiiflash_m69_get`); off = M68 path.
static M69_FAST: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m69_fast() -> bool { M69_FAST.load(Relaxed) }
pub fn set_m69_fast(on: bool) { M69_FAST.store(on, Relaxed); }
/// WiiFlash Mission 69: Wii no-wait present while the game is behind its frame rate (read by the report only here).
/// WiiFlash Mission 70: number/boolean fast paths in the AVM1 dispatch loop; off = M69 handlers.
static M70_FAST: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m70_fast() -> bool { M70_FAST.load(Relaxed) }
pub fn set_m70_fast(on: bool) { M70_FAST.store(on, Relaxed); }
/// WiiFlash Mission 71: exact property-lookup and dispatch improvements; off = M70.
/// Parts (bits): 0 M67 slot hash, 1 empty-map answer, 2 (unused), 3 If/StoreRegister in the loop,
/// 4 empty local scopes skipped, 5 non-clip objects pushed inline. PC: WIIFLASH_M71_MASK=<hex> selects parts.
static M71_MASK: AtomicU32 = AtomicU32::new(0x3f);
#[inline(always)] pub fn m71_on(part: u32) -> bool { M71_MASK.load(Relaxed) & (1 << part) != 0 }
pub fn m71_fast() -> bool { M71_MASK.load(Relaxed) != 0 }
pub fn set_m71_fast(on: bool) { M71_MASK.store(if on { 0x3f } else { 0 }, Relaxed); }
pub fn set_m71_mask(mask: u32) { M71_MASK.store(mask & 0x3f, Relaxed); }
/// WiiFlash Mission 72: number-key property cache (bit 0); off = M71. PC: WIIFLASH_M72_MASK=<hex>.
static M72_MASK: AtomicU32 = AtomicU32::new(0x1);
#[inline(always)] pub fn m72_on(part: u32) -> bool { M72_MASK.load(Relaxed) & (1 << part) != 0 }
pub fn m72_fast() -> bool { M72_MASK.load(Relaxed) != 0 }
pub fn set_m72_fast(on: bool) { M72_MASK.store(if on { 0x1 } else { 0 }, Relaxed); }
pub fn set_m72_mask(mask: u32) { M72_MASK.store(mask & 0x1, Relaxed); }
/// WiiFlash Mission 72: Flash updates run (always counted, one add per update; read by Measure Gameplay).
static M72_FRAMES: AtomicU32 = AtomicU32::new(0);
#[inline] pub fn m72_frames() -> u32 { M72_FRAMES.load(Relaxed) }
/// WiiFlash Mission 73: single-pass Push (bit 0); off = M72. PC: WIIFLASH_M73_MASK=<hex>.
static M73_MASK: AtomicU32 = AtomicU32::new(0x1);
#[inline(always)] pub fn m73_on(part: u32) -> bool { M73_MASK.load(Relaxed) & (1 << part) != 0 }
pub fn m73_fast() -> bool { M73_MASK.load(Relaxed) != 0 }
pub fn set_m73_fast(on: bool) { M73_MASK.store(if on { 0x1 } else { 0 }, Relaxed); }
pub fn set_m73_mask(mask: u32) { M73_MASK.store(mask & 0x1, Relaxed); }
/// WiiFlash Mission 74: interpreter step without the opcode sampler; off = M73 step. M74_PLAIN = on, M66 on and no
/// detailed recording (HOT_ON), kept up to date by set_m74_fast, set_m66_fast and hot_enable (one flag per action).
static M74_ON: AtomicBool = AtomicBool::new(true);
static M74_PLAIN: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m74_plain() -> bool { M74_PLAIN.load(Relaxed) }
pub fn m74_fast() -> bool { M74_ON.load(Relaxed) }
fn m74_update() { M74_PLAIN.store(M74_ON.load(Relaxed) && M66_FAST.load(Relaxed) && !HOT_ON.load(Relaxed), Relaxed); }
pub fn set_m74_fast(on: bool) { M74_ON.store(on, Relaxed); m74_update(); }
/// WiiFlash Mission 75: AVM1 lookups; bit 0 plain variable names, bit 1 hashed own-key test, bit 2 scope levels
/// without the repeated own-key test. Off = M74. PC: WIIFLASH_M75_MASK=<hex> selects parts.
static M75_MASK: AtomicU32 = AtomicU32::new(0x7);
#[inline(always)] pub fn m75_on(part: u32) -> bool { M75_MASK.load(Relaxed) & (1 << part) != 0 }
pub fn m75_fast() -> bool { M75_MASK.load(Relaxed) != 0 }
pub fn set_m75_fast(on: bool) { M75_MASK.store(if on { 0x7 } else { 0 }, Relaxed); }
pub fn set_m75_mask(mask: u32) { M75_MASK.store(mask & 0x7, Relaxed); }
static M69_PRESENT: AtomicBool = AtomicBool::new(true);
pub fn m69_present() -> bool { M69_PRESENT.load(Relaxed) }
pub fn set_m69_present(on: bool) { M69_PRESENT.store(on, Relaxed); }
/// WiiFlash Mission 67: NO_SCALE stages in a movie-sized, centred embed (true = on; sd:/wiiflash/m67-stage-off.txt = M66).
static M67_STAGE: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m67_stage() -> bool { M67_STAGE.load(Relaxed) }
pub fn set_m67_stage(on: bool) { M67_STAGE.store(on, Relaxed); }
/// WiiFlash Mission 91: the AVM2 built-in classes (playerglobal) are loaded only when something needs them
/// (an AVM2 root movie, an image loaded by AVM1) instead of for every movie. true = on;
/// sd:/wiiflash/m91-off.txt / WIIFLASH_M91_OFF = M90 (always loaded while the player is built).
static M91_LAZY_AVM2: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m91_lazy_avm2() -> bool { M91_LAZY_AVM2.load(Relaxed) }
pub fn set_m91_lazy_avm2(on: bool) { M91_LAZY_AVM2.store(on, Relaxed); }
/// Mission 91: how often the deferred AVM2 built-ins were loaded later (0 = never needed this session).
pub static M91_LATE_LOADS: AtomicU32 = AtomicU32::new(0);
/// WiiFlash Mission 94: SWF bitmap characters give the renderer a rebuild source (default on; m94-off.txt /
/// m94-residency-off.txt: off = M93).
pub static M94_BITMAP_SOURCES: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m94_bitmap_sources() -> bool { M94_BITMAP_SOURCES.load(Relaxed) }
/// Mission 102: a SWF bitmap whose texture is refused for memory gets a deferred handle (rebuilt at a later draw from its
/// exact source) instead of losing every fill that uses it (Wii m102-off.txt / PC WIIFLASH_M102_OFF: M100 behaviour).
pub static M102_DEFERRED_ON: AtomicBool = AtomicBool::new(true);
#[inline(always)] pub fn m102_deferred() -> bool { M102_DEFERRED_ON.load(Relaxed) }
/// Mission 102: deferred handles made (cumulative).
pub static M102_DEFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 103: zero-copy SWF bitmaps registered without a texture (built at the first visible draw); switch and count.
pub static M103_LAZY_ON: AtomicBool = AtomicBool::new(true);
pub static M103_LAZY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 104: bitmap caches (cacheAsBitmap / filters) at render: re-rendered because new (no texture), invalidated
/// (own or a descendant's content, filters, colour inside), matrix a/b/c/d changed (scale, rotation, skew; translation
/// alone never re-renders), size changed; and reused unchanged. Wrapping u32 since boot.
pub mod m104_cache {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub const NEW: usize = 0;
    pub const INVALIDATED: usize = 1;
    pub const MATRIX: usize = 2;
    pub const SIZE: usize = 3;
    pub const REUSED: usize = 4;
    /// unchanged but rendered again because the renderer's last render of it failed (Mission 104 retry)
    pub const RETRIED: usize = 5;
    pub const N: usize = 6;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    #[inline]
    pub fn add(i: usize) {
        C[i].fetch_add(1, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
}
pub fn set_m36_scope_fast(on: bool) { M36_SCOPE_FAST.store(on, Relaxed); }
/// Mission 37: a clip's shape hit test skips children its own bounds walk already proved to be
/// outside the point (see `MovieClip::hit_test_shape`). On by default (also on the Wii); the PC
/// runner can turn it off (WIIFLASH_M37_OFF) for A/B runs inside one binary.
static M37_HIT_SKIP: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn m37_hit_skip() -> bool { M37_HIT_SKIP.load(Relaxed) }
pub fn set_m37_hit_skip(on: bool) { M37_HIT_SKIP.store(on, Relaxed); }
/// Mission 42: child bounds computed once per clip shape hit test (see movie_clip.rs `m42_hit_test_shape`).
static M42_HIT_BOUNDS: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn m42_hit_bounds() -> bool { M42_HIT_BOUNDS.load(Relaxed) }
pub fn set_m42_hit_bounds(on: bool) { M42_HIT_BOUNDS.store(on, Relaxed); }
/// Mission 44: child-clip scope shortcut (`Scope::resolve`), on unless switched off (PC A/B: WIIFLASH_M44_OFF).
static M44_CLIP_RESOLVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
#[inline] pub fn m44_clip_resolve() -> bool { M44_CLIP_RESOLVE.load(Relaxed) }
pub fn set_m44_clip_resolve(on: bool) { M44_CLIP_RESOLVE.store(on, Relaxed); }
/// Mission 42 counters (PC probe feature only; no-ops otherwise): [clips on the M42 path, fallbacks (more than
/// 32 children), verify checks, verify mismatches]
pub mod m42_count {
    #[cfg(feature = "wiiflash_hit_probe")]
    pub static C: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
    #[inline(always)]
    pub fn add(_i: usize) {
        #[cfg(feature = "wiiflash_hit_probe")]
        C[_i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(feature = "wiiflash_hit_probe")]
    pub fn take() -> [u64; 4] { core::array::from_fn(|i| C[i].swap(0, std::sync::atomic::Ordering::Relaxed)) }
}
/// Mission 37, PC only (feature wiiflash_hit_probe): with WIIFLASH_M37_VERIFY every skipped child is
/// also tested the original way; any `true` is a disagreement. [skipped children, verified, disagreements,
/// clip nodes on the fast path]
#[cfg(feature = "wiiflash_hit_probe")]
pub mod m37_verify {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(false);
    pub static C: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    pub fn add(i: usize) { C[i].fetch_add(1, Relaxed); }
    pub fn take() -> [u64; 4] { core::array::from_fn(|i| C[i].swap(0, Relaxed)) }
}
/// Mission 37, PC investigation only (feature wiiflash_hit_probe; stubs otherwise, which inline
/// to nothing). Counts and optionally times the leaf operations of AVM1 `MovieClip.hitTest`, only
/// while such a call is running. Leaf operations never nest in each other, so times are exclusive.
/// WIIFLASH_HIT_PROBE: 1 count, 2 count + time leaves. WIIFLASH_HIT_DOUBLE=<leaf index + 1> runs
/// that leaf twice (result of the first kept): the added total time is the leaf's cost, untimed.
pub mod hit_probe {
    pub const C_N: usize = 17;
    pub const C_NAMES: [&str; C_N] = ["AVM hitTest shape calls", "AVM hitTest bounds calls", "AVM hitTest object calls",
        "clip nodes", "graphic nodes", "other nodes", "nodes rejected by bounds", "matrix walks", "matrix parent levels",
        "bounds nodes visited", "inverses", "shape geometry tests", "shape records in tested shapes", "shape geometry hits",
        "drawing tests", "mask tests", "AVM hitTest shape calls returning true"];
    pub const AVM_SHAPE: usize = 0; pub const AVM_BOUNDS: usize = 1; pub const AVM_OBJECT: usize = 2; pub const NODE_CLIP: usize = 3;
    pub const NODE_GRAPHIC: usize = 4; pub const NODE_OTHER: usize = 5; pub const BOUNDS_REJECT: usize = 6; pub const MATRIX: usize = 7;
    pub const MATRIX_LEVELS: usize = 8; pub const BOUNDS_NODES: usize = 9; pub const INVERSE: usize = 10; pub const SHAPE: usize = 11;
    pub const SHAPE_RECORDS: usize = 12; pub const SHAPE_HITS: usize = 13; pub const DRAWING: usize = 14; pub const MASK: usize = 15;
    pub const AVM_TRUE: usize = 16;
    pub const T_N: usize = 5;
    pub const T_NAMES: [&str; T_N] = ["matrix walk", "bounds walk", "inverse", "shape geometry", "drawing geometry"];
    pub const T_MATRIX: usize = 0; pub const T_BOUNDS: usize = 1; pub const T_INVERSE: usize = 2; pub const T_SHAPE: usize = 3; pub const T_DRAWING: usize = 4;

    #[cfg(feature = "wiiflash_hit_probe")]
    mod imp {
        use super::*;
        use std::cell::{Cell, RefCell};
        use std::collections::HashMap;
        use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
        use std::time::Instant;
        static MODE: AtomicU8 = AtomicU8::new(0);
        static DOUBLE: AtomicU8 = AtomicU8::new(0);
        thread_local! {
            static IN: Cell<u32> = const { Cell::new(0) };
            static C: [Cell<u64>; C_N] = [const { Cell::new(0) }; C_N];
            static T: [Cell<u64>; T_N] = [const { Cell::new(0) }; T_N];
            static NODES_NOW: Cell<u64> = const { Cell::new(0) };
            static TARGETS: RefCell<HashMap<String, [u64; 3]>> = RefCell::new(HashMap::new());
            static CUR: RefCell<String> = const { RefCell::new(String::new()) };
        }
        pub fn set(mode: u8, double: u8) { MODE.store(mode, Relaxed); DOUBLE.store(double, Relaxed); }
        #[inline] fn on() -> bool { MODE.load(Relaxed) != 0 && IN.with(|i| i.get()) != 0 }
        #[inline] pub fn count(i: usize, n: u64) { if on() { C.with(|c| c[i].set(c[i].get() + n)); if i <= NODE_OTHER && i >= NODE_CLIP { NODES_NOW.with(|x| x.set(x.get() + 1)); } } }
        /// Only `count` and `timed` calls between begin and end are recorded.
        pub fn begin(target: impl FnOnce() -> String) {
            if MODE.load(Relaxed) == 0 { return; }
            let first = IN.with(|i| { let v = i.get(); i.set(v + 1); v == 0 });
            if first && MODE.load(Relaxed) == 1 { CUR.with(|c| *c.borrow_mut() = target()); NODES_NOW.with(|x| x.set(0)); }
        }
        pub fn end(result: bool) {
            if MODE.load(Relaxed) == 0 { return; }
            if result { count(AVM_TRUE, 1); }
            let last = IN.with(|i| { let v = i.get().saturating_sub(1); i.set(v); v == 0 });
            if last && MODE.load(Relaxed) == 1 {
                let n = NODES_NOW.with(|x| x.get());
                let key = CUR.with(|c| std::mem::take(&mut *c.borrow_mut()));
                TARGETS.with(|t| { let mut t = t.borrow_mut(); let e = t.entry(key).or_default(); e[0] += 1; e[1] += n; e[2] = e[2].max(n); });
            }
        }
        #[inline]
        pub fn timed<R>(t: usize, f: impl Fn() -> R) -> R {
            if MODE.load(Relaxed) == 0 || IN.with(|i| i.get()) == 0 { return f(); }
            let twice = DOUBLE.load(Relaxed) as usize == t + 1;
            if MODE.load(Relaxed) == 2 {
                let s = Instant::now();
                let r = f();
                let ns = s.elapsed().as_nanos() as u64;
                T.with(|x| x[t].set(x[t].get() + ns));
                if twice { std::hint::black_box(f()); }
                r
            } else {
                let r = f();
                if twice { std::hint::black_box(f()); }
                r
            }
        }
        pub fn print() {
            if MODE.load(Relaxed) == 0 { return; }
            const N: u32 = 200_000;
            let t = Instant::now();
            for _ in 0..N { let a = Instant::now(); std::hint::black_box(a.elapsed()); }
            println!("hitprobe-timer: empty_timer_ns={:.1} mode={} double={}", t.elapsed().as_nanos() as f64 / N as f64, MODE.load(Relaxed), DOUBLE.load(Relaxed));
            C.with(|c| for i in 0..C_N { println!("hitprobe-count: {} = {}", C_NAMES[i], c[i].get()); });
            T.with(|x| for i in 0..T_N { println!("hitprobe-time: {} ns={}", T_NAMES[i], x[i].get()); });
            TARGETS.with(|t| { let t = t.borrow(); let mut v: Vec<_> = t.iter().collect(); v.sort_by_key(|(_, e)| std::cmp::Reverse(e[1]));
                for (k, e) in v.iter().take(12) { println!("hitprobe-target: {k} calls={} nodes={} max_nodes_per_call={}", e[0], e[1], e[2]); } });
        }
    }
    #[cfg(not(feature = "wiiflash_hit_probe"))]
    mod imp {
        pub fn set(_mode: u8, _double: u8) {}
        #[inline(always)] pub fn count(_i: usize, _n: u64) {}
        #[inline(always)] pub fn begin(_target: impl FnOnce() -> String) {}
        #[inline(always)] pub fn end(_result: bool) {}
        #[inline(always)] pub fn timed<R>(_t: usize, f: impl Fn() -> R) -> R { f() }
        pub fn print() {}
    }
    pub use imp::*;
}
pub const HOT_N: usize = 28;
pub const HOT_NAMES: [&str; HOT_N] = ["scope resolves", "scope levels walked", "paths in GetVariable", "child name lookups", "children examined",
    "script function calls", "native function calls", "clip references created", "clip references reused", "clip references re-resolved by path",
    "objects created", "Array.shift fast", "Array.shift slow", "Array.shift elements moved", "button checks", "button checks filtered", "child lookups skipped by filter",
    "GetMember number names (M63)", "number names without a string (M63)", "GetMember on undefined/null (M63)", "SetMember number names (M63)", "calls with a kept local scope (M63)",
    "property cache hits (M67)", "property cache fills (M67)", "property lookups by a different string (M67)", "number-key cache hits (M72)", "number-key cache fills (M72)", "reserved"];
/// Mission 63 counters (the last counter stays the reserved one the recorder times).
pub const HOT_M63_NUM_KEY: usize = 17; pub const HOT_M63_NUM_FAST: usize = 18; pub const HOT_M63_UNDEF: usize = 19; pub const HOT_M63_SET_NUM: usize = 20; pub const HOT_M63_KEPT_SCOPE: usize = 21;
pub const HOT_M67_HIT: usize = 22; pub const HOT_M67_FILL: usize = 23; pub const HOT_M67_OTHER: usize = 24;
pub const HOT_M72_HIT: usize = 25; pub const HOT_M72_FILL: usize = 26;
pub const HOT_SCOPE: usize = 0; pub const HOT_SCOPE_LEVEL: usize = 1; pub const HOT_VAR_PATH: usize = 2; pub const HOT_CHILD: usize = 3;
pub const HOT_CHILD_VISITED: usize = 4; pub const HOT_SCRIPT_CALL: usize = 5; pub const HOT_NATIVE_CALL: usize = 6; pub const HOT_CLIP_REF_NEW: usize = 7;
pub const HOT_CLIP_REF_REUSED: usize = 8; pub const HOT_CLIP_REF_PATH: usize = 9; pub const HOT_OBJECT: usize = 10; pub const HOT_SHIFT_FAST: usize = 11;
pub const HOT_SHIFT_SLOW: usize = 12; pub const HOT_SHIFT_ELEMENTS: usize = 13; pub const HOT_BUTTON: usize = 14; pub const HOT_BUTTON_FILTERED: usize = 15; pub const HOT_CHILD_FILTERED: usize = 16;
static HOT: [AtomicU32; HOT_N] = [const { AtomicU32::new(0) }; HOT_N];
static OPS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
static SAMPLE_TICK: AtomicU32 = AtomicU32::new(0);
/// One opcode in this many is timed.
pub const SAMPLE_EVERY: u32 = 64;
pub fn hot_enable(on: bool) {
    for c in &HOT { c.store(0, Relaxed); }
    for c in &OPS { c.store(0, Relaxed); }
    SAMPLE_TICK.store(0, Relaxed);
    STATE.with(|s| s.borrow_mut().op_t = [[0; 3]; 256]);
    HOT_ON.store(on && cfg!(feature = "wiiflash_profile"), Relaxed);
    m74_update();
}
pub fn hot_enabled() -> bool { HOT_ON.load(Relaxed) }
#[derive(Clone)]
pub struct HotSnapshot { pub counters: [u32; HOT_N], pub opcodes: [u32; 256] }
pub fn hot_snapshot() -> HotSnapshot {
    HotSnapshot { counters: core::array::from_fn(|i| HOT[i].load(Relaxed)), opcodes: core::array::from_fn(|i| OPS[i].load(Relaxed)) }
}
#[inline(always)]
pub fn hot(counter: usize) { hot_add(counter, 1); }
#[inline(always)]
pub fn hot_add(counter: usize, n: u32) {
    if cfg!(feature = "wiiflash_profile") && HOT_ON.load(Relaxed) {
        let c = &HOT[counter];
        c.store(c.load(Relaxed).saturating_add(n), Relaxed);
    }
}
fn family(op: u8) -> usize {
    FAMILY + match op {
        0x96 | 0x17 | 0x4c | 0x4d | 0x87 | 0x99 | 0x9d | 0x12 => 0,
        0x0a..=0x11 | 0x3f | 0x47..=0x4b | 0x50 | 0x51 | 0x60..=0x68 => 1,
        0x1c => 2,
        0x1d | 0x3c | 0x41 => 3,
        0x4e => 4,
        0x4f => 5,
        0x3d | 0x3e | 0x40 | 0x52 | 0x53 | 0x9b | 0x8e => 6,
        _ => 7,
    }
}
/// Counts the opcode and times one in `SAMPLE_EVERY`. Off: one load and a branch.
#[inline(always)]
pub fn opcode(op: u8) -> Option<Scope> {
    if cfg!(feature = "wiiflash_profile") && HOT_ON.load(Relaxed) { opcode_detailed(op) } else { None }
}
#[inline(never)]
fn opcode_detailed(op: u8) -> Option<Scope> {
    let c = &OPS[op as usize];
    c.store(c.load(Relaxed).saturating_add(1), Relaxed);
    let tick = SAMPLE_TICK.load(Relaxed).wrapping_add(1);
    SAMPLE_TICK.store(tick, Relaxed);
    if tick % SAMPLE_EVERY == 0 { Some(scope_op(family(op), op as u16)) } else { None }
}
#[inline]
pub fn frame() { M72_FRAMES.store(M72_FRAMES.load(Relaxed).wrapping_add(1), Relaxed); if active() { STATE.with(|s| { let mut s=s.borrow_mut();
    if s.enabled { s.data.frames+=1; } }); } }
#[inline]
pub fn clip() { if active() { STATE.with(|s| { let mut s=s.borrow_mut();
    if s.enabled { s.data.clips+=1; } }); } }
#[inline]
pub fn hit_test() { if active() { STATE.with(|s| { let mut s=s.borrow_mut();
    if s.enabled { s.data.hit_tests+=1; } }); } }
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn disabled_has_no_samples() { enable(false); { let _s=scope(TICK); }
        assert_eq!(snapshot(false).buckets[TICK].calls,0); }
    #[test] #[cfg(feature="wiiflash_profile")]
    fn nested_scopes_count_once_and_reset() { enable(true);
        { let _a=scope(TICK); { let _b=scope(AVM1); std::hint::black_box((0..10000).sum::<u64>()); } }
        let d=snapshot(true); assert_eq!(d.buckets[TICK].calls,1);
        assert_eq!(d.buckets[AVM1].calls,1); assert_eq!(snapshot(false).buckets[AVM1].calls,0);
        enable(false); }
}

#[inline] pub fn button_check() {if active(){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled{s.data.button_checks+=1;}})}}
#[inline] pub fn handler_names(n:u64) {if active(){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled{s.data.handler_names+=n;}})}}
pub fn gc_delta(before:[u64;8],after:[u64;8]) {if active(){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled{for i in 0..8{s.data.gc_counts[i]=s.data.gc_counts[i].saturating_add(after[i].saturating_sub(before[i]));}}})}}

#[inline] pub fn detail(cat:usize)->Option<Scope>{if active(){Some(scope(cat))}else{None}}

pub fn gc_phase(phase:usize){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled && phase<4{s.data.gc_phases[phase]+=1;}})}

pub fn setup_alloc(before:[u64;8],after:[u64;8]){if active(){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled{for i in 0..2{s.data.setup_gc[i]=s.data.setup_gc[i].saturating_add(after[i].saturating_sub(before[i]));}}})}}

#[inline] pub fn string_source(i:usize){if active(){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled{s.data.string_sources[i]+=1;}})}}

pub fn movie_path(segments:u64){if active(){STATE.with(|s|{let mut s=s.borrow_mut();if s.enabled{s.data.movie_paths[0]+=1;s.data.movie_paths[1]+=segments;}})}}

/// Mission 113: Wii replay clock (getTimer = the recorded value while a replay runs; u32::MAX = real time).
pub static M113_REPLAY_TIME: AtomicU32 = AtomicU32::new(u32::MAX);
#[cfg(target_os="rvl-ios")]
#[inline(always)]
pub fn wii_timer(real_ms:u32)->u32{match M113_REPLAY_TIME.load(Relaxed){u32::MAX=>real_ms,t=>t}}
// Mission17: opt-in PC replay clock. No state or code is compiled for the Wii.
#[cfg(not(target_os="rvl-ios"))]
std::thread_local!{static BENCH_TIME:std::cell::Cell<Option<u32>>=const{std::cell::Cell::new(None)};}
#[cfg(not(target_os="rvl-ios"))]
pub fn set_bench_time(time:Option<u32>){BENCH_TIME.with(|t|t.set(time));}
#[cfg(not(target_os="rvl-ios"))]
pub fn bench_time()->Option<u32>{BENCH_TIME.with(|t|t.get())}
/// Mission 90 (PC only): getTimer runs this many times faster than real time, so the PC harness sees a game the
/// way a CPU that many times slower would (time-budgeted ActionScript loops do less work per slice). Default 1.
#[cfg(not(target_os="rvl-ios"))]
pub static PC_TIME_SCALE: AtomicU32 = AtomicU32::new(1);

/// Mission 118 (PC diagnostics): called with the running count at every AS3 BitmapData.draw (unset = nothing).
pub static M118_DRAW_HOOK: std::sync::OnceLock<fn(u32)> = std::sync::OnceLock::new();
pub static M118_DRAWS: AtomicU32 = AtomicU32::new(0);

/// Mission 118 (R2): NewFunction+Pop pairs removed by the AVM2 peephole optimizer (off = m118-deadfunc-off.txt), and
/// how many pairs were removed (one per method body place, at verification).
pub static M118_DEADFUNC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 125 (E2): fused AVM2 ops (avm2::optimizer::wiiflash_m125_fuse; m125-avm2fuse-off.txt) and the number of
/// each kind made at verification (local-if-true, local-if-false, local-slot, local-local, set-get local, slot-slot,
/// pop-if-true, pop-if-false).
pub static M125_FUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 127 (B4): compare-and-branch fusion on/off (m127-cmpfuse-off.txt; read before any method is verified) and
/// sequences fused per kind (Equals, StrictEquals, LessThan, LessEquals, GreaterThan, GreaterEquals, null test).
pub static M127_FUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M127_FUSED: [std::sync::atomic::AtomicU32; 7] = [const { std::sync::atomic::AtomicU32::new(0) }; 7];
pub static M125_FUSED: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];
pub static M118_DEADFUNC_COUNT: AtomicU32 = AtomicU32::new(0);

/// Mission 118 (PC diagnostics): AVM2 objects created per class (count, slots) while M118_CENSUS is on.
pub static M118_CENSUS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static M118_CENSUS_TAB: std::sync::Mutex<Option<std::collections::HashMap<String, (u64, u64)>>> = std::sync::Mutex::new(None);
#[cold]
#[inline(never)]
pub fn m118_census_note(name: String, slots: usize) {
    if let Ok(mut g) = M118_CENSUS_TAB.lock() {
        let e = g.get_or_insert_with(Default::default).entry(name).or_insert((0, 0));
        e.0 += 1;
        e.1 += slots as u64;
    }
}
/// Takes the census (sorted by count, largest first).
pub fn m118_census_take() -> Vec<(String, u64, u64)> {
    let mut v: Vec<_> = M118_CENSUS_TAB.lock().ok().and_then(|mut g| g.take()).unwrap_or_default().into_iter().map(|(k, (c, s))| (k, c, s)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v
}
/// Mission 90 (PC only): the getTimer value: the replay clock when set, else real time times PC_TIME_SCALE.
#[cfg(not(target_os="rvl-ios"))]
pub fn pc_timer(real_ms:u32)->u32{match M113_REPLAY_TIME.load(Relaxed){u32::MAX=>bench_time().unwrap_or_else(||real_ms.wrapping_mul(PC_TIME_SCALE.load(Relaxed))),t=>t}}
#[cfg(all(test,not(target_os="rvl-ios")))]
mod benchmark_clock_tests{#[test]fn benchmark_clock_is_explicit_resettable_and_bounded(){super::set_bench_time(None);assert_eq!(super::bench_time(),None);super::set_bench_time(Some(25));assert_eq!(super::bench_time(),Some(25));super::set_bench_time(Some(u32::MAX));assert_eq!(super::bench_time(),Some(u32::MAX));super::set_bench_time(None);assert_eq!(super::bench_time(),None);}}

/// Mission 20, PC investigation only (never in a Wii build). Mode, from WIIFLASH_CHILD_PROBE:
/// 0 off; 1 count everything (slow, never timed); 2 time every scan; 3 scan twice (the extra
/// time measures the scan's cost without relying on a timer around it).
#[cfg(feature = "wiiflash_child_probe")]
pub mod child_probe {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed};
    static MODE: AtomicU8 = AtomicU8::new(0);
    static TIME_HIT: AtomicU64 = AtomicU64::new(0);
    static TIME_MISS: AtomicU64 = AtomicU64::new(0);
    static CALL_HIT: AtomicU64 = AtomicU64::new(0);
    static CALL_MISS: AtomicU64 = AtomicU64::new(0);
    thread_local! {
        static SITE: Cell<usize> = const { Cell::new(0) };
        static S: RefCell<Stats> = RefCell::new(Stats::default());
    }
    pub const SITES: [&str; 5] = ["other", "has_property fallback", "get_property", "GetVariable path", "reference re-resolve"];
    #[derive(Default)]
    pub struct Stats {
        c: HashMap<&'static str, u64>,
        site: [[u64; 2]; 5],
        buckets: [[u64; 2]; 6],
        names: HashMap<String, [u64; 2]>,
        containers: HashMap<usize, [u64; 3]>,
        frame_pairs: HashSet<(usize, u64)>,
        frame_containers: HashSet<usize>,
        last: (usize, u64),
        frames: u64,
    }
    pub fn mode() -> u8 { MODE.load(Relaxed) }
    pub fn set_mode(m: u8) { MODE.store(m, Relaxed); S.with(|s| *s.borrow_mut() = Stats::default()); }
    #[inline] pub fn site(n: usize) { SITE.with(|s| s.set(n)); }
    pub fn mutation(kind: &'static str) { if mode() == 1 { S.with(|s| *s.borrow_mut().c.entry(kind).or_default() += 1); } }
    pub fn frame() {
        if mode() == 1 { S.with(|s| { let mut s = s.borrow_mut(); s.frames += 1; s.frame_pairs.clear();
            let n = s.frame_containers.len() as u64; *s.c.entry("distinct containers, summed per frame").or_default() += n; s.frame_containers.clear(); }); }
    }
    #[inline] pub fn timed(ns: u64, hit: bool) {
        let (t, c) = if hit { (&TIME_HIT, &CALL_HIT) } else { (&TIME_MISS, &CALL_MISS) };
        t.store(t.load(Relaxed) + ns, Relaxed); c.store(c.load(Relaxed) + 1, Relaxed);
    }
    fn fnv(units: impl Iterator<Item = u16>) -> u64 {
        let mut h = 0xcbf29ce484222325u64;
        for u in units { h ^= u as u64; h = h.wrapping_mul(0x100000001b3); }
        h ^ (h >> 29)
    }
    pub fn hash(name: &ruffle_wstr::WStr) -> u64 { fnv(name.iter()) }
    /// `children`: names of every child this scan could have examined. `visited`: children examined.
    #[allow(clippy::too_many_arguments)]
    pub fn count(container: usize, name: &ruffle_wstr::WStr, case_sensitive: bool, pending: bool, children: &[(usize, u64)], visited: usize, equal_len: usize, hit: bool) {
        let which = SITE.with(|s| s.replace(0));
        S.with(|s| {
            let mut s = s.borrow_mut();
            let h = hash(name);
            let key = (container, h);
            let add = |s: &mut Stats, k: &'static str, n: u64| *s.c.entry(k).or_default() += n;
            add(&mut s, "lookups", 1);
            add(&mut s, if hit { "hits" } else { "misses" }, 1);
            add(&mut s, "children examined", visited as u64);
            add(&mut s, if hit { "children examined on hits" } else { "children examined on misses" }, visited as u64);
            add(&mut s, "total children in searched lists", children.len() as u64);
            add(&mut s, "equal-length name comparisons", equal_len as u64);
            if pending { add(&mut s, "lookups with pending removals (depth-list path)", 1); }
            if !case_sensitive { add(&mut s, "case-insensitive lookups", 1); }
            if children.is_empty() { add(&mut s, "lookups on empty lists", 1); }
            if s.last == key { add(&mut s, "same container and name as previous lookup", 1); }
            s.last = key;
            if !s.frame_pairs.insert(key) { add(&mut s, "repeat of a pair already looked up this frame", 1); }
            s.frame_containers.insert(container);
            s.site[which][hit as usize] += 1;
            let b = match children.len() { 0 => 0, 1..=7 => 1, 8..=31 => 2, 32..=127 => 3, 128..=511 => 4, _ => 5 };
            s.buckets[b][hit as usize] += 1;
            let e = s.names.entry(name.to_utf8_lossy().into_owned()).or_default();
            e[hit as usize] += 1;
            let e = s.containers.entry(container).or_default();
            e[0] += 1; e[1] += visited as u64; e[2] = children.len() as u64;
            if !hit {
                let len = name.len();
                if !children.iter().any(|c| c.0 == len) { add(&mut s, "misses rejected by a child-name length mask", 1); }
                for (bits, label) in [(64u64, "misses rejected by 64-bit filter"), (256, "misses rejected by 256-bit filter"), (1024, "misses rejected by 1024-bit filter")] {
                    let bit = |h: u64| (h % bits, (h >> 32) % bits);
                    let (a, b) = bit(h);
                    let set: HashSet<u64> = children.iter().flat_map(|c| { let (x, y) = bit(c.1); [x, y] }).collect();
                    if !set.contains(&a) || !set.contains(&b) { add(&mut s, label, 1); }
                }
                // Children examined with a filter, had it been 256 bits.
                let (a, b) = (h % 256, (h >> 32) % 256);
                let set: HashSet<u64> = children.iter().flat_map(|c| [c.1 % 256, (c.1 >> 32) % 256]).collect();
                if !(set.contains(&a) && set.contains(&b)) { add(&mut s, "children skipped by 256-bit filter", visited as u64); }
            }
        });
    }
    /// Mission 44: Scope::resolve outcome counters.
    pub const R_NAMES: [&str; 12] = ["resolves", "M36 own-plain fast path", "found: own property (has_own_property)",
        "found: non-display object, prototype chain", "found: display object, child clip (not '_', not own)", "found: display object, not own and not a child (prototype or display fallback)",
        "level miss on display object", "level miss on other object", "reached global fallback",
        "found level 0", "found level 1", "found level 2+"];
    pub static R: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
    #[inline] pub fn r(i: usize) { R[i].store(R[i].load(Relaxed) + 1, Relaxed); }
    /// 0 off, 1 every level, 2 display-object levels only, 3 other levels only.
    pub fn double() -> u8 { std::env::var("WIIFLASH_M44_DOUBLE").ok().and_then(|s| s.parse().ok()).unwrap_or(0) }
    pub fn print() {
        for (i, n) in R_NAMES.iter().enumerate() { println!("m44resolve: {n} = {}", R[i].load(Relaxed)); }
        let (th, tm, ch, cm) = (TIME_HIT.load(Relaxed), TIME_MISS.load(Relaxed), CALL_HIT.load(Relaxed), CALL_MISS.load(Relaxed));
        if mode() == 2 || mode() == 4 {
            const N: u32 = 200_000;
            let t = std::time::Instant::now();
            for _ in 0..N { let a = std::time::Instant::now(); std::hint::black_box(a.elapsed()); }
            let empty = t.elapsed().as_nanos() as f64 / N as f64;
            println!("childprobe-time: hit_calls={ch} hit_ns={th} miss_calls={cm} miss_ns={tm} empty_timer_ns={empty:.1}");
        }
        S.with(|s| {
            let s = s.borrow();
            let f = s.frames.max(1) as f64;
            let mut keys: Vec<_> = s.c.iter().collect();
            keys.sort();
            for (k, v) in keys { println!("childprobe: {k} = {v} ({:.1}/frame)", *v as f64 / f); }
            for (i, n) in SITES.iter().enumerate() { println!("childprobe-site: {n} miss={:.1}/f hit={:.1}/f", s.site[i][0] as f64 / f, s.site[i][1] as f64 / f); }
            for (i, n) in ["0", "1-7", "8-31", "32-127", "128-511", "512+"].iter().enumerate() { println!("childprobe-size: {n} miss={:.1}/f hit={:.1}/f", s.buckets[i][0] as f64 / f, s.buckets[i][1] as f64 / f); }
            let mut names: Vec<_> = s.names.iter().collect();
            names.sort_by_key(|(_, v)| std::cmp::Reverse(v[0] + v[1]));
            for (n, v) in names.iter().take(14) { println!("childprobe-name: {n:?} miss={:.1}/f hit={:.1}/f", v[0] as f64 / f, v[1] as f64 / f); }
            let mut cs: Vec<_> = s.containers.values().collect();
            cs.sort_by_key(|v| std::cmp::Reverse(v[1]));
            for v in cs.iter().take(6) { println!("childprobe-container: lookups={:.1}/f examined={:.1}/f children_at_last_lookup={}", v[0] as f64 / f, v[1] as f64 / f, v[2]); }
            println!("childprobe: frames = {}", s.frames);
        });
    }
}

/// Mission 90 (PC diagnostics, off by default): exclusive/inclusive wall time per AVM2 bytecode method and per
/// first-call verification, to find which ActionScript function a long AVM2 stall is spent in. One relaxed load
/// and a branch per call when off. Only the Ruffle thread enters it.
pub mod m90_methods {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::time::Instant;
    pub static ON: AtomicBool = AtomicBool::new(false);
    #[derive(Default, Clone)]
    pub struct Row { pub name: String, pub excl_ns: u64, pub incl_ns: u64, pub calls: u64, pub worst_ns: u64 }
    #[derive(Default)]
    struct St { stack: Vec<(usize, Instant, u64)>, rows: HashMap<usize, Row> }
    thread_local! { static ST: RefCell<St> = RefCell::new(St::default()); }
    pub struct Guard(bool);
    #[inline]
    pub fn enter(key: usize, name: impl FnOnce() -> String) -> Guard {
        if !ON.load(Relaxed) { return Guard(false); }
        ST.with(|s| { let mut s = s.borrow_mut();
            if !s.rows.contains_key(&key) { let n = name(); s.rows.insert(key, Row { name: n, ..Row::default() }); }
            s.stack.push((key, Instant::now(), 0)); });
        Guard(true)
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0 { return; }
            ST.with(|s| { let mut s = s.borrow_mut();
                let Some((key, t, child)) = s.stack.pop() else { return };
                let el = t.elapsed().as_nanos() as u64;
                let recursive = s.stack.iter().any(|e| e.0 == key);
                if let Some(p) = s.stack.last_mut() { p.2 += el; }
                if let Some(r) = s.rows.get_mut(&key) {
                    r.excl_ns += el.saturating_sub(child); r.calls += 1; r.worst_ns = r.worst_ns.max(el);
                    if !recursive { r.incl_ns += el; }
                }
            });
        }
    }
    /// Rows sorted by exclusive time, largest first.
    pub fn take() -> Vec<Row> {
        ST.with(|s| { let mut s = s.borrow_mut();
            let mut v: Vec<Row> = s.rows.drain().map(|(_, r)| r).collect();
            v.sort_by(|a, b| b.excl_ns.cmp(&a.excl_ns)); v })
    }
}

/// Mission 125 (E1, PC only): AVM2 op histogram. WIIFLASH_M125_OPS=1 in the PC harness: counts every executed op by
/// kind, every adjacent pair (candidates for fused ops) and ops per method. Off: one relaxed load per op (PC only).
#[cfg(not(target_os = "rvl-ios"))]
pub mod m125_ops {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(false);
    #[derive(Default)]
    struct St { names: HashMap<u64, String>, ops: HashMap<u64, u64>, pairs: HashMap<(u64, u64), u64>, methods: HashMap<usize, (String, u64, u64)>, total: u64 }
    thread_local! { static ST: RefCell<St> = RefCell::new(St::default()); }
    #[inline]
    pub fn on() -> bool { ON.load(Relaxed) }
    /// A stable id for an enum variant (its discriminant, hashed).
    pub fn kind<T>(v: &T) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::mem::discriminant(v).hash(&mut h);
        h.finish()
    }
    pub fn op(prev: u64, kind: u64, name: impl FnOnce() -> String) {
        ST.with(|s| { let mut s = s.borrow_mut();
            if !s.names.contains_key(&kind) { let n = name(); s.names.insert(kind, n); }
            *s.ops.entry(kind).or_default() += 1;
            if prev != u64::MAX { *s.pairs.entry((prev, kind)).or_default() += 1; }
            s.total += 1; });
    }
    pub fn method(key: usize, label: impl FnOnce() -> String, ops: u64) {
        ST.with(|s| { let mut s = s.borrow_mut();
            let e = s.methods.entry(key).or_insert_with(|| (label(), 0, 0));
            e.1 += ops; e.2 += 1; });
    }
    /// Report (and reset): the top `n` ops, pairs and methods.
    pub fn report(n: usize) -> String {
        ST.with(|s| { let mut s = s.borrow_mut();
            let t = s.total.max(1) as f64;
            let nm = |k: &u64, s: &St| s.names.get(k).cloned().unwrap_or_else(|| format!("#{k}"));
            let mut o = format!("m125ops total {}
", s.total);
            let mut v: Vec<_> = s.ops.iter().map(|(k, c)| (*c, *k)).collect(); v.sort_by(|a, b| b.cmp(a));
            for (c, k) in v.iter().take(n) { o += &format!("m125ops op {:6.2}% {:10} {}
", *c as f64 * 100.0 / t, c, nm(k, &s)); }
            let mut v: Vec<_> = s.pairs.iter().map(|(k, c)| (*c, *k)).collect(); v.sort_by(|a, b| b.cmp(a));
            for (c, (a, b)) in v.iter().take(n) { o += &format!("m125ops pair {:6.2}% {:10} {} -> {}
", *c as f64 * 100.0 / t, c, nm(a, &s), nm(b, &s)); }
            let mut v: Vec<_> = s.methods.values().cloned().collect(); v.sort_by(|a, b| b.1.cmp(&a.1));
            for (l, c, calls) in v.iter().take(n) { o += &format!("m125ops method {:6.2}% {:10} ops {:8} calls {}
", *c as f64 * 100.0 / t, c, calls, l); }
            *s = St::default();
            o })
    }
}

/// Mission 99: native stack guard for the thread that runs the player. `m99_stack_guard_install(size, reserve)` is
/// called first thing on that thread (its stack is [sp - size, sp) give or take the few frames above); afterwards
/// `m99_stack_low()` is true when the current stack pointer is inside the lowest `reserve` bytes of that stack. Other
/// threads never match (their stacks are elsewhere). Off (never installed) = M98.
pub static M99_STACK_LO: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static M99_STACK_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Mission 99: calls refused by the guard (each one is an AVM1 recursion-limit error or an AVM2 Error #1023).
pub static M99_STACK_TRIPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 99: lowest stack pointer seen by the guard checks on the guarded thread (usize::MAX = none yet).
pub static M99_STACK_MIN_SP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
pub static M99_STACK_SIZE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn m99_stack_guard_install(size: usize, reserve: usize) {
    let x = 0u8;
    let sp = std::hint::black_box(&x) as *const u8 as usize;
    let lo = sp.saturating_sub(size);
    M99_STACK_LO.store(lo, std::sync::atomic::Ordering::Relaxed);
    M99_STACK_SIZE.store(size, std::sync::atomic::Ordering::Relaxed);
    M99_STACK_LIMIT.store(lo + reserve.min(size / 2), std::sync::atomic::Ordering::Relaxed);
}
#[inline(always)]
pub fn m99_stack_low() -> bool {
    let lim = M99_STACK_LIMIT.load(std::sync::atomic::Ordering::Relaxed);
    if lim == 0 {
        return false;
    }
    let x = 0u8;
    let sp = std::hint::black_box(&x) as *const u8 as usize;
    if sp < M99_STACK_MIN_SP.load(std::sync::atomic::Ordering::Relaxed) {
        m99_stack_min(sp);
    }
    sp < lim && m99_stack_trip(sp)
}
#[cold]
#[inline(never)]
fn m99_stack_min(sp: usize) {
    if sp >= M99_STACK_LO.load(std::sync::atomic::Ordering::Relaxed) {
        M99_STACK_MIN_SP.store(sp, std::sync::atomic::Ordering::Relaxed);
    }
}
/// Mission 99: bytes of the guarded stack used at the deepest AVM1/AVM2 call so far (0 = none or guard off).
pub fn m99_stack_deepest() -> usize {
    let (lo, min) = (M99_STACK_LO.load(std::sync::atomic::Ordering::Relaxed), M99_STACK_MIN_SP.load(std::sync::atomic::Ordering::Relaxed));
    let size = M99_STACK_SIZE.load(std::sync::atomic::Ordering::Relaxed);
    if lo == 0 || min == usize::MAX { 0 } else { (lo + size).saturating_sub(min) }
}
#[cold]
#[inline(never)]
fn m99_stack_trip(sp: usize) -> bool {
    if sp < M99_STACK_LO.load(std::sync::atomic::Ordering::Relaxed) {
        return false; // another thread's stack
    }
    // Mission 121 (B1): an escape request lowers the limit to "always"; the hook runs here (player thread) and never
    // returns. Without a request (or below the real limit) this is the Mission 99 trip as before.
    if !crate::wiiflash_m121::on_trip(sp) {
        return false;
    }
    M99_STACK_TRIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

/// WiiFlash Mission 106: updates, GC allocations and collect_debt nanoseconds since the counters were last taken
/// (Measure Gameplay: GC allocations per update and GC time per update).
pub mod m106_gc {
    // 32-bit atomics only (PowerPC has no 64-bit atomics): microseconds, allocation deltas from the low 32 bits.
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub static UPDATES: AtomicU32 = AtomicU32::new(0);
    pub static US: AtomicU32 = AtomicU32::new(0);
    pub static WORST_US: AtomicU32 = AtomicU32::new(0);
    pub static ALLOCS: AtomicU32 = AtomicU32::new(0);
    static LAST_TOTAL: AtomicU32 = AtomicU32::new(0);
    /// Mission 124 (E2): cumulative GC microseconds (wrapping; never reset by `take`), GC cycles finished in
    /// `collect_debt` (the phase went back to Sleep), and cycles finished by the M116 pressure GC (finish_cycle).
    pub static M124_TOTAL_US: AtomicU32 = AtomicU32::new(0);
    pub static M124_CYCLES: AtomicU32 = AtomicU32::new(0);
    pub static M124_FORCED: AtomicU32 = AtomicU32::new(0);
    /// Mission 124 (E2): cumulative GC-managed allocations (low 32 bits of gc-arena's counter, wrapping).
    pub static M124_ALLOCS: AtomicU32 = AtomicU32::new(0);
    /// Mission 124 (K): microseconds in forced full cycles, bounded slices run, microseconds in them.
    pub static M124_FORCED_US: AtomicU32 = AtomicU32::new(0);
    pub static M124_SLICES: AtomicU32 = AtomicU32::new(0);
    pub static M124_SLICE_US: AtomicU32 = AtomicU32::new(0);
    #[inline]
    pub fn note(ns: u64, total_allocs: u64) {
        let us = (ns.min(u32::MAX as u64) as u32).wrapping_add(500) / 1000; // one 32-bit division per update
        M124_TOTAL_US.fetch_add(us, Relaxed); // Mission 124 (E2): never reset (per-loop differences)
        UPDATES.fetch_add(1, Relaxed);
        US.fetch_add(us, Relaxed);
        WORST_US.fetch_max(us, Relaxed);
        let t = total_allocs as u32;
        M124_ALLOCS.store(t, Relaxed);
        let last = LAST_TOTAL.swap(t, Relaxed);
        ALLOCS.fetch_add(t.wrapping_sub(last), Relaxed);
    }
    /// (updates, allocations, GC microseconds, worst GC microseconds) since the last take; then zero.
    pub fn take() -> (u32, u32, u32, u32) {
        (UPDATES.swap(0, Relaxed), ALLOCS.swap(0, Relaxed), US.swap(0, Relaxed), WORST_US.swap(0, Relaxed))
    }
}

/// WiiFlash Mission 106: SetMember on undefined/null skipped (no throwaway object).
/// Mission 107 (m107-cache-off.txt / WIIFLASH_M107_CACHE_OFF): text fields invalidate cacheAsBitmap/filter caches
/// on _x/_y writes only when the position changes (edit_text.rs set_x/set_y); skips counted.
pub static M107_CACHE: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn m107_cache() -> bool { M107_CACHE.load(Relaxed) }
pub static M107_TEXTPOS_SKIPS: AtomicU32 = AtomicU32::new(0);
pub static M106_SET_UNDEF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
