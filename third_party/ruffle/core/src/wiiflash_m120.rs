//! WiiFlash Mission 120 ("AS3 memory diet"): switches of the engine-side changes. The player sets them at startup from
//! empty files in SD:/wiiflash/ (src/m120.rs; m120-off.txt turns every Mission 120 change off) or, in the PC harness,
//! from WIIFLASH_M120_* variables. Every change keeps ActionScript behaviour identical; only memory layout changes.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// A1: a verified method's op list and exception table are trimmed to their length (no growth slack kept).
/// Switch m120-opshrink-off.txt.
pub static OP_SHRINK: AtomicBool = AtomicBool::new(true);

#[inline]
pub fn op_shrink() -> bool {
    OP_SHRINK.load(Relaxed)
}

/// A2: a parsed ABC (game or built-in) keeps the place of each method body's bytecode in the movie's SWF data (which
/// stays in memory, unchanged, as long as the movie) instead of a copy. Switch m120-coderef-off.txt.
pub static CODE_REF: AtomicBool = AtomicBool::new(true);

/// A2: (block, offset) of `data` (an ABC) inside `movie`'s data, when the switch is on and it lies there. Block u32::MAX =
/// the body (core); WiiFlash Mission 149: else the segment holding the DoABC payload (SwfMovieData::wiiflash_locate).
pub fn abc_in_movie(data: &[u8], movie: crate::tag_utils::SwfMovie<'_>) -> Option<(u32, u32)> {
    if !CODE_REF.load(Relaxed) || data.is_empty() {
        return None;
    }
    movie.wiiflash_locate(data)
}

/// A3: vtables share an identical resolved-traits map (same entries, same iteration order) instead of each holding a
/// copy. Switch m120-vtshare-off.txt.
pub static VTABLE_SHARE: AtomicBool = AtomicBool::new(true);
/// A3 counters: maps shared / maps built (diagnostics).
pub static VT_SHARED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static VT_BUILT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[inline]
pub fn vtable_share() -> bool {
    VTABLE_SHARE.load(Relaxed)
}

pub fn note_vtable_share(shared: bool) {
    if shared { &VT_SHARED } else { &VT_BUILT }.fetch_add(1, Relaxed);
}

/// A5: an AS3 object's dynamic-property table and bound-method list are allocated when first used (an empty one costs
/// 4 bytes each). Switch m120-objslim-off.txt (allocated at construction).
pub static OBJ_SLIM: AtomicBool = AtomicBool::new(true);

#[inline]
pub fn obj_slim() -> bool {
    OBJ_SLIM.load(Relaxed)
}
