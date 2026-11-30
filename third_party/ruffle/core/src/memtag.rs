//! WiiFlash Mission #7 (project-local overlay addition): memory attribution tags.
//!
//! A subsystem marks a region with `let _g = memtag::scope(memtag::X);`; heap
//! allocations made on this thread while the guard lives are attributed to X by
//! a frontend allocator that chooses to read `current()`. Nothing here allocates,
//! and with an allocator that ignores tags the cost is one thread-local write
//! per scope entry/exit. Behaviour of Ruffle is unchanged.
use std::cell::Cell;

pub const OTHER: u8 = 0;
pub const SWF_LOAD: u8 = 1;
pub const PLAYER_INIT: u8 = 2;
pub const AVM: u8 = 3;
pub const RENDER: u8 = 4;
pub const BITMAP_DECODE: u8 = 5;
pub const TEXTURE: u8 = 6;
pub const SHAPE_BUFFERS: u8 = 7;
pub const OFFSCREEN: u8 = 8;
pub const FILTER: u8 = 9;
pub const SOUND_DATA: u8 = 10;
pub const AUDIO_MIX: u8 = 11;
pub const LOADER: u8 = 12;
pub const BITMAPDATA: u8 = 13;
pub const FONT: u8 = 14;
pub const HARNESS: u8 = 15;
pub const AVM2_GLOBALS: u8 = 16;
pub const AVM1_GLOBALS: u8 = 17;
pub const INPUT: u8 = 18;
pub const PRELOAD: u8 = 19;
pub const SHAPE_DEFS: u8 = 20;
pub const BITMAP_DEFS: u8 = 21;
pub const SOUND_DEFS: u8 = 22;
pub const ABC: u8 = 23;
/// Mission 91: phases of the AVM2 built-in class load (playerglobal) and the stage, for the memory profiler.
pub const AVM2G_PARSE: u8 = 24;
pub const AVM2G_TUNIT: u8 = 25;
pub const AVM2G_CLASSES: u8 = 26;
pub const AVM2G_SYSDEFS: u8 = 27;
pub const AVM2G_TOPLEVEL: u8 = 28;
pub const AVM2G_GLOBALS: u8 = 29;
pub const AVM2G_DOMAIN: u8 = 30;
pub const STAGE_INIT: u8 = 31;
/// Mission 91: AVM2 structures (nested inside the phases above; the innermost scope wins).
pub const AVM2_VTABLE: u8 = 32;
pub const AVM2_CLASS_DEF: u8 = 33;
pub const AVM2_CLASS_TRAITS: u8 = 34;
pub const AVM2_METHOD: u8 = 35;
pub const AVM2_CLASS_OBJECT: u8 = 36;
pub const AVM2_POOL_STRING: u8 = 37;
pub const AVM2_POOL_NAME: u8 = 38;
pub const AVM2_TRAIT: u8 = 39;
/// Mission 115: the parsed AbcFile of a game's DoABC (swf::avm2::read::Reader::read), inside ABC.
pub const ABC_PARSE: u8 = 40;
/// Mission 118: AVM2 method verification (the parsed and optimized Op list kept for each method once it has run).
pub const AVM2_VERIFIED: u8 = 41;
pub const COUNT: usize = 42;

pub const NAMES: [&str; COUNT] = [
    "other/frontend",
    "SWF file+decompress+parse",
    "player init",
    "AVM1/AVM2 + timeline (incl. GC objects)",
    "render (tessellation, command lists)",
    "bitmap decode (JPEG/lossless -> RGBA)",
    "GX textures",
    "GX shape vertex buffers",
    "offscreen (BitmapData.draw/caches) scratch",
    "filter scratch",
    "sound data (registered sounds)",
    "audio mixer/decoders",
    "loader (loadMovie/URLLoader)",
    "BitmapData pixel buffers",
    "fonts/glyphs",
    "harness (PC only)",
    "AVM2 playerglobal (built-in classes)",
    "AVM1 globals",
    "input events (ActionScript handlers)",
    "preload: timelines/sprites/text/buttons",
    "shape definitions (parsed DefineShape)",
    "bitmap definitions (compressed copies)",
    "sound definitions (DefineSound parse)",
    "AVM2 bytecode (ABC load)",
    "AVM2 built-ins: ABC parse",
    "AVM2 built-ins: translation unit + early classes",
    "AVM2 built-ins: load_classes (all class definitions)",
    "AVM2 built-ins: system class definitions",
    "AVM2 built-ins: Toplevel script + system classes",
    "AVM2 built-ins: globals script + native classes",
    "AVM2 built-ins: domain memory",
    "stage construction (incl. AVM2 Stage object)",
    "AVM2 vtables (resolved traits, slot/method tables)",
    "AVM2 class definitions (Class::from_abc_index)",
    "AVM2 class traits (Class::load_traits)",
    "AVM2 methods (Method::from_method_index)",
    "AVM2 class objects (ClassObject::from_class)",
    "AVM2 constant-pool strings (interned)",
    "AVM2 constant-pool namespaces/multinames",
    "AVM2 traits (Trait::from_abc_trait)",
    "AVM2 game ABC parse (AbcFile)",
    "AVM2 verified methods (Op lists)",
];

/// Explicit per-session counters (cheap atomics, also on the Wii where there is
/// no tagging allocator). Reset by the frontend when a game is loaded.
pub mod counters {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    /// Bytes of sound data registered with the mixer (copied from the SWF).
    pub static SOUND_BYTES: AtomicUsize = AtomicUsize::new(0);
    pub static SOUNDS: AtomicUsize = AtomicUsize::new(0);
    /// SWF bitmaps decoded to RGBA (cumulative count and bytes this session).
    pub static BITMAP_DECODES: AtomicUsize = AtomicUsize::new(0);
    pub static BITMAP_DECODE_BYTES: AtomicUsize = AtomicUsize::new(0);
    pub fn add(c: &AtomicUsize, n: usize) {
        c.fetch_add(n, Relaxed);
    }
    pub fn get(c: &AtomicUsize) -> usize {
        c.load(Relaxed)
    }
    pub fn reset() {
        for c in [&SOUND_BYTES, &SOUNDS, &BITMAP_DECODES, &BITMAP_DECODE_BYTES] {
            c.store(0, Relaxed);
        }
    }
}

thread_local! {
    static CURRENT: Cell<u8> = const { Cell::new(OTHER) };
}

pub fn current() -> u8 {
    CURRENT.try_with(|c| c.get()).unwrap_or(OTHER)
}

pub struct Scope(u8);

impl Drop for Scope {
    fn drop(&mut self) {
        let _ = CURRENT.try_with(|c| c.set(self.0));
    }
}

/// Attribute this thread's allocations to `tag` until the guard is dropped.
#[must_use]
pub fn scope(tag: u8) -> Scope {
    Scope(CURRENT.try_with(|c| c.replace(tag)).unwrap_or(OTHER))
}
