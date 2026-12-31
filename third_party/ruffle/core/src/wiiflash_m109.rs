//! WiiFlash Mission 109: AVM1 interpreter core. Switches (set once at startup by the player: m109-off.txt and one
//! file per change, PC env WIIFLASH_M109_*) and plain counters (load + store, no atomic read-modify-write).
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Kept-scope calls (M63) extended: see function.rs.
pub static CALL: AtomicBool = AtomicBool::new(true);
/// Display-object GetMember: one lookup for clip properties.
pub static MEMBER: AtomicBool = AtomicBool::new(true);
/// Fused `Push ..., register, constant` + `GetMember` (m109-fuse-off.txt).
pub static FUSE: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn fuse_on() -> bool { FUSE.load(Relaxed) }
/// PC measurement only (WIIFLASH_M109_DECODE_PROBE): every Push record and action header is decoded a second time
/// (result discarded) to measure what decoding costs; never set on the Wii.
pub static DECODE_PROBE: AtomicBool = AtomicBool::new(false);
/// Verify mode: run the new path and the old path and count differences (PC only, slow).
pub static VERIFY: AtomicBool = AtomicBool::new(false);

#[inline(always)]
pub fn call_on() -> bool { CALL.load(Relaxed) }
#[inline(always)]
pub fn member_on() -> bool { MEMBER.load(Relaxed) }
#[inline(always)]
pub fn verify() -> bool { cfg!(not(target_os = "rvl-ios")) && VERIFY.load(Relaxed) } // M140 (B): PC-only mode, constant false on the Wii

pub const N: usize = 45;
pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
pub const NAMES: [&str; N] = [
    "script calls", "kept-scope calls", "fresh scopes", "arguments objects", "super objects",
    "not eligible: named params", "not eligible: arguments flags", "not eligible: super flags", "not eligible: body scan",
    "kept scope busy (re-entered)", "kept scope retired (touched)", "v5 (non-closure) calls",
    "verify compared", "verify differences", "member clip fast", "member clip fallback",
    "GetMember m69 hits", "GetMember m69 misses on clips", "GetMember m69 misses other", "clip get: path property",
    "clip get: child", "clip get: display property", "clip get: none", "GetMember total",
    "child lookups with pending removals (depth-list scan)", "child lookups scanned (render list)", "GetVariable total", "CallMethod total",
    "CallMethod on clips", "fused Push+GetMember", "fuse refused after the pattern matched", "fused Push+GetVariable", "fused GetVariable+Push+GetMember chains",
    "resolve: own value at level 0", "resolve: own value at level 1", "resolve: own value at level 2+", "resolve: clip child",
    "resolve: has_property + get", "resolve: not found (path property)", "resolve: levels skipped (empty local)", "resolve: levels examined",
    "SetTarget scopes reused", "SetTarget scopes made", "kept locals reset (arguments/super)", "kept locals retired",
];
pub const SCRIPT_CALLS: usize = 0; pub const KEPT: usize = 1; pub const FRESH: usize = 2; pub const ARGS: usize = 3;
pub const SUPER: usize = 4; pub const NE_PARAMS: usize = 5; pub const NE_ARGS: usize = 6; pub const NE_SUPER: usize = 7;
pub const NE_SCAN: usize = 8; pub const BUSY: usize = 9; pub const RETIRED: usize = 10; pub const V5: usize = 11;
pub const VERIFY_N: usize = 12; pub const VERIFY_DIFF: usize = 13; pub const MEMBER_FAST: usize = 14; pub const MEMBER_FALLBACK: usize = 15;

#[inline(always)]
pub fn count(i: usize) { let c = &C[i]; c.store(c.load(Relaxed).wrapping_add(1), Relaxed); }
pub fn take() -> [u32; N] { core::array::from_fn(|i| C[i].swap(0, Relaxed)) }
pub fn peek() -> [u32; N] { core::array::from_fn(|i| C[i].load(Relaxed)) }
/// Calls of functions refused by the M63 body scan, by the first refused opcode (diagnostic).
pub static SCAN_OP: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
#[inline(always)]
pub fn count_scan_op(op: u8) { let c = &SCAN_OP[op as usize]; c.store(c.load(Relaxed).wrapping_add(1), Relaxed); }
pub const GM_HIT: usize = 16; pub const GM_MISS_CLIP: usize = 17; pub const GM_MISS_OTHER: usize = 18;
pub const CG_PATH: usize = 19; pub const CG_CHILD: usize = 20; pub const CG_DISPLAY: usize = 21; pub const CG_NONE: usize = 22;
pub const GM_TOTAL: usize = 23;
pub const CHILD_PENDING: usize = 24; pub const CHILD_SCAN: usize = 25; pub const GV_TOTAL: usize = 26; pub const CM_TOTAL: usize = 27;
pub const CM_CLIP: usize = 28;
pub const FUSED: usize = 29; pub const FUSE_REFUSED: usize = 30;
pub const FUSED_VAR: usize = 31; pub const FUSED_CHAIN: usize = 32;

/// The decode work of one action at `bytes` (opcode, length, Push values with their constant/register operands), for
/// the decode-cost probe. Returns a checksum so the work is not optimised away.
#[inline(always)]
pub fn decode_probe(bytes: &[u8]) -> u32 {
    let Some(&op) = bytes.first() else { return 0 };
    if op < 0x80 { return op as u32; }
    let Some(l) = bytes.get(1..3) else { return 0 };
    let len = u16::from_le_bytes([l[0], l[1]]) as usize;
    let mut sum = op as u32 ^ len as u32;
    if op != 0x96 { return sum; }
    let Some(body) = bytes.get(3..3 + len) else { return sum };
    let mut pos = 0;
    while pos < body.len() {
        let tag = body[pos];
        pos += 1;
        let size = match tag {
            0 => body[pos..].iter().position(|v| *v == 0).map_or(body.len() - pos, |z| z + 1),
            1 | 7 => 4, 2 | 3 => 0, 4 | 5 | 8 => 1, 6 => 8, 9 => 2, _ => break,
        };
        // operand: what the push reads (constant index / register / first byte), no per-byte hashing
        sum = sum.wrapping_add(*body.get(pos).unwrap_or(&0) as u32);
        pos += size;
    }
    sum
}
pub const RS_OWN0: usize = 33; pub const RS_CHILD: usize = 36; pub const RS_HAS: usize = 37; pub const RS_NONE: usize = 38; pub const RS_SKIP: usize = 39; pub const RS_LEVEL: usize = 40;
/// Fewer heap allocations for the same results (m109-alloc-off.txt): objects of known size get their property
/// capacity up front, clip paths are built in one buffer, lower-case frame labels are looked up without a copy.
pub static ALLOC: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn alloc_on() -> bool { ALLOC.load(Relaxed) }
pub const TARGET_REUSED: usize = 41; pub const TARGET_NEW: usize = 42;
/// SetTarget scope reuse (m109-target-off.txt).
pub static TARGET: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn target_on() -> bool { TARGET.load(Relaxed) }
pub const LOCALS_RESET: usize = 43; pub const LOCALS_RETIRED: usize = 44;
/// Kept scopes for functions whose flags define `arguments`/`super` as locals (m109-locals-off.txt).
pub static LOCALS: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn locals_on() -> bool { LOCALS.load(Relaxed) }
/// Investigation counters (lookup breakdowns): counted on the PC only, compiled out of the Wii build.
#[inline(always)]
pub fn diag(i: usize) {
    #[cfg(not(target_os = "rvl-ios"))]
    count(i);
    #[cfg(target_os = "rvl-ios")]
    let _ = i;
}
