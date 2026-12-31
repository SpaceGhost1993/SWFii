//! WiiFlash Mission 143 (A2/A3): predecoded AVM1 action streams ("p-code").
//!
//! An action block (everything `Activation::run_actions_ref` runs: DoAction, DoInitAction, clip events, button
//! actions, function bodies) that starts a second time is decoded ONCE into a compact op array: 8 bytes per action
//! (`Op`), the action's byte offset (`offs`, 4 bytes) and a side table of Push values (`Item`, 16 bytes each). The
//! executor (`activation/wiiflash_m143_exec.rs`) then runs the ops: no opcode re-read, no record-length checks, no
//! Push value re-parse, no compare tree over opcodes (the op kind is one dense byte matched through one jump table),
//! jumps go straight to an op index, and fused heads (superinstructions) are chosen once at build time instead of
//! being re-detected with byte scans on every execution (M109/M112).
//!
//! Exactness rules (the byte interpreter stays the reference):
//! * Only payload-less actions, well-formed Push records (the M73 acceptance rules), Jump/If with a 2-byte payload whose
//!   target is an action boundary of the block (or at/after its end = implicit return), and StoreRegister with a
//!   1-byte payload run natively, each through the SAME handler or M70/M71 fast path the byte interpreter uses.
//! * Every other action (ConstantPool, DefineFunction(2), Try, With, WaitForFrame(2), GetUrl, SetTarget, GotoLabel,
//!   unknown opcodes, anything malformed, jumps to non-boundaries or before the block) is an explicit `K_BYTES` op: the
//!   executor runs that one action through the byte interpreter's own step at its byte offset, then continues at the
//!   op that starts where the reader stopped; when no op starts there (a skip into the middle of an action, a jump
//!   outside the block), the rest of the run continues in the byte interpreter from that exact position.
//! * The 2000-action timeout counter advances once per original action (fused heads add the actions they consume and
//!   refuse to fuse across the check, as M109 did), and once more at the end of the block (as `do_action` counts the
//!   end-of-code test).
//! * A fused head keeps its component ops in the array: a refused fusion runs the head as its plain first action and
//!   continues with the next op; a jump into the middle of a fused group lands on an intact component op.
//! * Nothing in a stream points into the GC heap: constant-pool entries and registers are read at run time (the pool
//!   can change between runs), strings in Push records are made at run time from the bytecode (M100 cache).
//!
//! Lifetime: streams are owned by the per-player cache (`Cache`, a field of `Avm1`), dropped with the player (session
//! end: M142 reclamation keeps working). A slot holds a `Weak` to the movie body: equal `Weak::as_ptr` means the same
//! live body (the weak count keeps the body's `Arc` allocation from being reused while the slot names it), so a slot
//! can never match a different movie loaded at the same address. Bounded: 1,024 slots (2-way, 20 KiB on the Wii) and a
//! byte budget for all streams; allocation failures only leave a block to the byte interpreter. Hard memory pressure
//! (M94 controller, `release`) empties every cache at its next lookup and holds new builds until `allow`.
//! Switch: m143-pcode-off.txt (PC env WIIFLASH_M143_PCODE_OFF), fusion only: m143-fuse-off.txt (WIIFLASH_M143_FUSE_OFF).

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Weak};

/// Predecoded streams on/off (m143-pcode-off.txt).
pub static ON: AtomicBool = AtomicBool::new(true);
/// Fused heads on/off (m143-fuse-off.txt): off = every head runs as its plain first action.
pub static FUSE: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn on() -> bool {
    ON.load(Relaxed)
}
#[inline(always)]
pub fn fuse_on() -> bool {
    FUSE.load(Relaxed)
}

/// A block is predecoded when it starts for the HOT-th time (frame scripts that run once are never predecoded).
pub const HOT: u32 = 2;
/// A block of more than BIG bytes is predecoded at its HOT_BIG-th start (large init scripts that run a few times do not
/// take the budget from small hot functions).
pub const BIG: u32 = 2048;
pub const HOT_BIG: u32 = 16;
/// Byte budget for all live streams (ops + offsets + items). PC experiments: WIIFLASH_M143_BUDGET_KIB.
pub static BUDGET: AtomicUsize = AtomicUsize::new(512 * 1024);

/// PC only (WIIFLASH_M143_STATS): ops run per kind and op pairs (A3 candidate selection). Never on the Wii.
pub static STATS: AtomicBool = AtomicBool::new(false);
#[cfg(not(target_os = "rvl-ios"))]
pub static PAIRS: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
#[cfg(not(target_os = "rvl-ios"))]
#[inline(never)]
pub fn stat_pair(prev: u8, k: u8) {
    let mut p = PAIRS.lock().unwrap();
    if p.is_empty() {
        p.resize(256 * 257, 0);
    }
    p[prev as usize * 256 + k as usize] += 1;
    p[256 * 256 + k as usize] += 1;
}
/// PC only: the op histogram and the most frequent pairs.
#[cfg(not(target_os = "rvl-ios"))]
pub fn stats_report() -> String {
    let p = PAIRS.lock().unwrap();
    if p.is_empty() {
        return "no stats".into();
    }
    let total: u64 = p[256 * 256..].iter().sum();
    let mut ks: Vec<(u64, usize)> = (0..256).map(|k| (p[256 * 256 + k], k)).filter(|x| x.0 > 0).collect();
    ks.sort_by(|a, b| b.cmp(a));
    let mut out = format!("ops run {total}\nkinds:");
    for (n, k) in ks.iter().take(40) {
        out += &format!(" {k:02x}={n}");
    }
    let mut ps: Vec<(u64, usize)> = (0..256 * 256).map(|i| (p[i], i)).filter(|x| x.0 > 0).collect();
    ps.sort_by(|a, b| b.cmp(a));
    out += "\npairs:";
    for (n, i) in ps.iter().take(60) {
        out += &format!(" {:02x}>{:02x}={n}", i / 256, i % 256);
    }
    out
}
/// Largest block predecoded (actions); larger ones stay with the byte interpreter.
pub const MAX_OPS: usize = 16384;
const SETS: usize = 512;
const WAYS: usize = 2;

// Op kinds. 0x00..=0x7F: the payload-less action with that opcode (run natively). Others:
pub const K_BYTES: u8 = 0x80;
pub const K_STOREREG: u8 = 0x87;
pub const K_PUSH: u8 = 0x96;
pub const K_JUMP: u8 = 0x99;
pub const K_IF: u8 = 0x9D;
/// Push (n >= 2, ending in a register and a constant) + GetMember (M109 pattern A).
pub const K_PUSH_GM: u8 = 0xA0;
/// Push (n >= 1, ending in a constant) + GetVariable (M109 pattern B); `a` = 1: + Push(constant) + GetMember follows.
pub const K_PUSH_GV: u8 = 0xA1;
/// Not + If (`x` = the If's target): branch when the popped value is false (Not is pure, so this is exactly Not, If).
pub const K_NOT_IF: u8 = 0xA2;
/// StoreRegister + Pop (`a` = register): the popped value goes to the register.
pub const K_STOREREG_POP: u8 = 0xA3;
/// Push v1..v(n-1), constant c + GetMember on the value below c (not M109 pattern A).
pub const K_PUSH_GM2: u8 = 0xA4;
/// Push one number or register + Subtract/Multiply/Divide/Add2/Less2/Greater (`a` = that opcode): the M70 number path
/// on the stack top and the pushed value, without pushing it.
pub const K_PUSH_ARITH: u8 = 0xA5;

/// One action. Push / fused heads: `x` = first item, `b` = item count. Jump/If: `x` = target op index (`ops.len()` =
/// end of block). StoreRegister: `a` = register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Op {
    pub k: u8,
    pub a: u8,
    pub b: u16,
    pub x: u32,
}

/// A Push value, decoded as the M73 push decodes it (every number kind is the f64 the byte path produces).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Undef,
    Null,
    Bool(bool),
    Num(f64),
    Reg(u8),
    Const(u16),
    /// A string literal: absolute offset and length of its bytes in the movie body (made at run time, M100 cache).
    Str(u32, u32),
}

pub struct Stream {
    pub ops: Box<[Op]>,
    /// Absolute byte offset (in the movie body) of each op's action.
    pub offs: Box<[u32]>,
    pub items: Box<[Item]>,
    bytes: std::cell::Cell<usize>,
    /// Mission 145 (B): hotness count and compiled native code.
    pub native: crate::avm1::wiiflash_m145_native::Slot,
    /// Mission 146 (B2-B4): one index hint per GetMember / GetVariable / SetMember op (`a` = 1, `x` = its hint), see
    /// `crate::wiiflash_m146::SITE`. Plain integers: nothing in them points anywhere. Hotness admission: made at the
    /// stream's `HINT_AT`-th run, only within their own cap (`HINT_CAP`, 2 bytes per site; separate from the stream
    /// budget, so hint tables never push streams out); cold streams have none.
    pub hints: std::cell::OnceCell<Box<[crate::wiiflash_m146::Hint]>>,
    /// Mission 146: number of hint sites, and runs counted towards admission (saturating at HINT_AT).
    pub sites: u32,
    pub hint_runs: std::cell::Cell<u8>,
}

/// Mission 146 (B): runs before a stream gets its hints.
pub const HINT_AT: u8 = 8;
/// Mission 146 (B): live bytes of hint tables, and their cap.
pub static HINT_LIVE: AtomicUsize = AtomicUsize::new(0);
pub static HINT_PEAK: AtomicUsize = AtomicUsize::new(0);
pub const HINT_CAP: usize = 64 << 10;

impl Drop for Stream {
    fn drop(&mut self) {
        LIVE_BYTES.fetch_sub(self.bytes.get(), Relaxed);
        if let Some(h) = self.hints.get() {
            HINT_LIVE.fetch_sub(h.len() * 2, Relaxed);
        }
    }
}

impl Stream {
    /// Mission 146 (B2): the hint of GetMember op `i` (None: not a GetMember op, hints off).
    #[inline(always)]
    pub fn hint(&self, i: usize) -> Option<&crate::wiiflash_m146::Hint> {
        match self.ops.get(i) {
            Some(&Op { k: 0x4e | 0x1c | 0x4f, a: 1, x, .. }) if crate::wiiflash_m146::site_on() => self.hints.get()?.get(x as usize),
            _ => None,
        }
    }

    /// Mission 146 (B): count a run; at the HINT_AT-th, make the hints if the budget allows (a refused stream runs
    /// without hints from then on; counted).
    #[inline(always)]
    pub fn hint_admit(&self) {
        let r = self.hint_runs.get();
        if r < HINT_AT {
            self.hint_runs.set(r + 1);
            if r + 1 == HINT_AT {
                self.hint_make();
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn hint_make(&self) {
        let add = self.sites as usize * 2;
        if HINT_LIVE.load(Relaxed) + add > HINT_CAP {
            crate::wiiflash_m146::count(crate::wiiflash_m146::H_BUDGET);
            return;
        }
        let mut v = Vec::new();
        if v.try_reserve_exact(self.sites as usize).is_err() {
            crate::wiiflash_m146::count(crate::wiiflash_m146::H_BUDGET);
            return;
        }
        v.resize_with(self.sites as usize, || std::cell::Cell::new(0));
        if self.hints.set(v.into_boxed_slice()).is_ok() {
            crate::wiiflash_m146::count(crate::wiiflash_m146::H_MADE);
            let live = HINT_LIVE.load(Relaxed) + add;
            HINT_LIVE.store(live, Relaxed);
            if live > HINT_PEAK.load(Relaxed) {
                HINT_PEAK.store(live, Relaxed);
            }
        }
    }

    /// The op that starts at absolute offset `pos`, if any.
    #[inline]
    pub fn op_at(&self, pos: usize) -> Option<usize> {
        self.offs.binary_search(&(pos as u32)).ok()
    }
}

// Counters (plain wrapping; Measure Gameplay / PC line).
pub const C_RUNS: usize = 0; // block runs through a stream
pub const C_INSTALL: usize = 1; // cache slot (re)installed
pub const C_BUILDS: usize = 2;
pub const C_BUILD_FAIL: usize = 3; // allocation refused, over budget or too large
pub const C_BYTES_OPS: usize = 4; // K_BYTES ops run (fallback actions)
pub const C_EXITS: usize = 5; // runs continued in the byte interpreter (no op at the reader's position)
pub const C_FUSED_GM: usize = 6;
pub const C_FUSED_GV: usize = 7;
pub const C_FUSED_CHAIN: usize = 8;
pub const C_FUSE_REFUSED: usize = 9;
pub const C_EVICT: usize = 10; // a slot holding a stream replaced
pub const C_RELEASES: usize = 11;
pub const C_OPS: usize = 12; // ops built (all streams, cumulative)
pub const C_FALLBACK_OPS: usize = 13; // K_BYTES ops built (cumulative)
pub const C_FUSED_NOTIF: usize = 16;
pub const C_FUSED_SRPOP: usize = 17;
pub const C_FUSED_GM2: usize = 18;
pub const C_FUSED_ARITH: usize = 19;
pub const C_SWEEPS: usize = 14; // budget full: streams not run since the last sweep dropped
pub const C_SWEPT: usize = 15;
pub const C_DEFERRED: usize = 20; // misses that left both ways' streams in place (second chance)
pub const C_SKIPPED: usize = 21; // M147: builds not tried (the block's known size cannot fit and no sweep is due)
pub const C_SWEEP_HELD: usize = 22; // M147: sweeps not run (too few stream runs since the last one)
pub const C_N: usize = 23;

/// WiiFlash Mission 147 (E2, switch m147-off.txt): paced stream admission. Physical beta 1.46 (SM63, owner export):
/// builds 20,798, sweeps 886, dropped 20,044, build failures 624 = thrashing; PC reproduction at the 64 KiB pressure
/// cap (M144 halving floor): builds 21,254, sweeps 1,902, dropped 20,363, failures 859, 2.06 M ops decoded. A budget
/// refusal is found only after the whole block was decoded; it then swept every stream not run "since the last sweep"
/// (with sweeps back to back that window is a few runs, so hot streams went), decoded again, and the refused block
/// tried again 2 starts later. M147: (1) a sweep runs only after SWEEP_MIN_RUNS stream runs (and 8 per live stream)
/// since the last one; (2) a block refused for the budget waits HOT << refusals starts (up to 2^10); (3) while its
/// last measured size cannot fit and no sweep is due, it is not decoded at all. Streams and their results unchanged.
pub static M147_PACE: AtomicBool = AtomicBool::new(true);
pub const SWEEP_MIN_RUNS: u32 = 4096;
pub static COUNTS: [AtomicU32; C_N] = [const { AtomicU32::new(0) }; C_N];
#[inline(always)]
pub fn count(i: usize) {
    COUNTS[i].store(COUNTS[i].load(Relaxed).wrapping_add(1), Relaxed);
}
pub static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
/// Mission 147 (E2): stream bytes of the last build refused for the budget
static LAST_NEED: AtomicUsize = AtomicUsize::new(0);
pub static PEAK_BYTES: AtomicUsize = AtomicUsize::new(0);
static HOLD: AtomicBool = AtomicBool::new(false);
static RELEASE_GEN: AtomicU32 = AtomicU32::new(0);

/// WiiFlash Mission 144 (C18): render bounds of a scrollRect object = its scroll rectangle (display_object.rs
/// render_bounds_with_transform). Off: m144-scrollbounds-off.txt (src/m144.rs).
pub static M144_SCROLL_BOUNDS: AtomicBool = AtomicBool::new(true);
#[inline]
pub fn m144_scroll_bounds_on() -> bool {
    M144_SCROLL_BOUNDS.load(std::sync::atomic::Ordering::Relaxed)
}

/// WiiFlash Mission 144 (H1/H2): bounded pressure hold. Physical beta 1.43 (SM63 after Fancy Pants, export 2): live 0 KiB
/// with 4 releases: M143's hold lasted until 8 readings of >= 9 MiB obtainable (never on a fragmented heap: largest
/// 163 KiB) and HOLD is global while the controller is made per game, so a hold could last for the rest of the game and
/// into the next one. M144: each release halves a pressure cap on the budget (floor CAP_FLOOR); builds resume after a
/// quiet period without a new refusal (`resume`, M94 controller); full budget at real calm (`allow`) or a new player
/// (`session_reset`). Off (m144-avm1hold-off.txt): M143.
pub static M144_BOUNDED: AtomicBool = AtomicBool::new(true);
/// Mission 144 (H5): Equals2 on two Numbers by the M70 path (byte interpreter and streams) and fused after a one-value
/// Push (K_PUSH_ARITH). SM63 replay: Push>Equals2 433 K pairs; Equals2 had no fast path. m144-eqfast-off.txt.
pub static M144_EQ: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn m144_eq_on() -> bool {
    M144_EQ.load(Relaxed)
}
pub const CAP_FLOOR: usize = 64 * 1024;
static CAP: AtomicUsize = AtomicUsize::new(usize::MAX);
/// [resumes after a quiet period, session resets that cleared a hold, lowest cap KiB (0 = never capped)]
pub static M144_STATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
#[inline]
fn budget() -> usize {
    BUDGET.load(Relaxed).min(CAP.load(Relaxed))
}

/// Hard memory pressure (M94 controller): every cache drops its streams at its next lookup; no builds until `allow`
/// (M144: or `resume`). Returns the stream bytes that will be freed.
pub fn release() -> usize {
    HOLD.store(true, Relaxed);
    crate::avm1::wiiflash_m145_native::release(); // Mission 145 (B): native code goes too (deferred while it runs)
    RELEASE_GEN.store(RELEASE_GEN.load(Relaxed).wrapping_add(1), Relaxed);
    count(C_RELEASES);
    if M144_BOUNDED.load(Relaxed) {
        let c = (budget() / 2).max(CAP_FLOOR);
        CAP.store(c, Relaxed);
        let k = (c >> 10) as u32;
        let lo = M144_STATS[2].load(Relaxed);
        if lo == 0 || k < lo {
            M144_STATS[2].store(k, Relaxed);
        }
    }
    LIVE_BYTES.load(Relaxed)
}
/// Memory is calm again: builds allowed (full budget).
pub fn allow() {
    HOLD.store(false, Relaxed);
    CAP.store(usize::MAX, Relaxed);
}
/// Mission 144: no new refusal for a while (memory may still be low): builds allowed again under the reduced cap.
pub fn resume() {
    if M144_BOUNDED.load(Relaxed) && HOLD.swap(false, Relaxed) {
        M144_STATS[0].fetch_add(1, Relaxed);
    }
}
/// Mission 144: a player is made or dropped: no hold or cap carried over from another game.
pub fn session_reset() {
    if !M144_BOUNDED.load(Relaxed) {
        return;
    }
    if HOLD.swap(false, Relaxed) {
        M144_STATS[1].fetch_add(1, Relaxed);
    }
    CAP.store(usize::MAX, Relaxed);
}
pub fn m144_line() -> String {
    format!("avm1 stream hold bounded {} (held now {}, cap {} KiB, resumes {}, session resets that cleared a hold {}, lowest cap {} KiB) | equals fast path {}",
        M144_BOUNDED.load(Relaxed) as u8, HOLD.load(Relaxed) as u8, budget() >> 10, M144_STATS[0].load(Relaxed),
        M144_STATS[1].load(Relaxed), M144_STATS[2].load(Relaxed), M144_EQ.load(Relaxed) as u8)
}

pub fn line() -> String {
    let c = |i: usize| COUNTS[i].load(Relaxed);
    format!(
        "pcode {} fuse {}: runs {} builds {} (fail {}) ops {} (fallback {}) live {} KiB (peak {} KiB) sweeps {} (dropped {}) installs {} evict {} kept by second chance {} bytes-ops {} exits {} fused gm {} gv {} chain {} not-if {} reg-pop {} gm2 {} arith {} refused {} releases {} | M147 paced {} (builds skipped {}, sweeps held {})",
        if on() { "on" } else { "off" },
        if fuse_on() { "on" } else { "off" },
        c(C_RUNS),
        c(C_BUILDS),
        c(C_BUILD_FAIL),
        c(C_OPS),
        c(C_FALLBACK_OPS),
        LIVE_BYTES.load(Relaxed) / 1024,
        PEAK_BYTES.load(Relaxed) / 1024,
        c(C_SWEEPS),
        c(C_SWEPT),
        c(C_INSTALL),
        c(C_EVICT),
        c(C_DEFERRED),
        c(C_BYTES_OPS),
        c(C_EXITS),
        c(C_FUSED_GM),
        c(C_FUSED_GV),
        c(C_FUSED_CHAIN),
        c(C_FUSED_NOTIF),
        c(C_FUSED_SRPOP),
        c(C_FUSED_GM2),
        c(C_FUSED_ARITH),
        c(C_FUSE_REFUSED),
        c(C_RELEASES),
        M147_PACE.load(Relaxed) as u8,
        c(C_SKIPPED),
        c(C_SWEEP_HELD),
    )
}

/// Payload-less actions run natively (the executor has an arm for each; every other byte is K_BYTES).
pub fn native_simple(op: u8) -> bool {
    matches!(op,
        0x00 | 0x04..=0x15 | 0x17 | 0x18 | 0x1c | 0x1d | 0x20..=0x2c | 0x30..=0x37 | 0x3a..=0x55 | 0x60..=0x69)
}

/// Parses a Push record body with the M73 acceptance rules (tags 0..9, complete values, at most `cap` values).
/// None = the record is not accepted (the op becomes K_BYTES).
fn parse_push(body: &[u8], body_abs: usize, cap: usize, out: &mut Vec<Item>) -> Option<u16> {
    let mut pos = 0usize;
    let mut n = 0usize;
    while pos < body.len() {
        if n >= cap {
            return None;
        }
        let tag = body[pos];
        pos += 1;
        let item = match tag {
            0 => {
                let z = body[pos..].iter().position(|v| *v == 0)?;
                let it = Item::Str((body_abs + pos) as u32, z as u32);
                pos += z + 1;
                it
            }
            1 => {
                let b = body.get(pos..pos + 4)?;
                pos += 4;
                Item::Num(f32::from_bits(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) as f64)
            }
            2 => Item::Null,
            3 => Item::Undef,
            4 => {
                let r = *body.get(pos)?;
                pos += 1;
                Item::Reg(r)
            }
            5 => {
                let v = *body.get(pos)?;
                pos += 1;
                Item::Bool(v != 0)
            }
            6 => {
                let b = body.get(pos..pos + 8)?;
                pos += 8;
                let mut a = [0u8; 8];
                a.copy_from_slice(b);
                Item::Num(f64::from_bits(u64::from_le_bytes(a).rotate_left(32)))
            }
            7 => {
                let b = body.get(pos..pos + 4)?;
                pos += 4;
                Item::Num(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
            }
            8 => {
                let i = *body.get(pos)?;
                pos += 1;
                Item::Const(i as u16)
            }
            9 => {
                let b = body.get(pos..pos + 2)?;
                pos += 2;
                Item::Const(u16::from_le_bytes([b[0], b[1]]))
            }
            _ => return None,
        };
        if out.try_reserve(1).is_err() {
            return None;
        }
        out.push(item);
        n += 1;
    }
    Some(n as u16)
}

/// Decodes the block [start, end) of `entire` (absolute offsets). None when a buffer cannot be allocated or the block
/// is too large (the block then stays with the byte interpreter). `cap` = the M73 push value limit.
/// Why a block got no stream.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Over the byte budget (may succeed after a sweep).
    Budget,
    /// Allocation refused or block too large (never retried).
    Never,
}

pub fn build(entire: &[u8], start: usize, end: usize, cap: usize) -> Result<Stream, Refused> {
    build_inner(entire, start, end, cap).ok_or(Refused::Never)?
}

fn build_inner(entire: &[u8], start: usize, end: usize, cap: usize) -> Option<Result<Stream, Refused>> {
    let mut ops: Vec<Op> = Vec::new();
    let mut offs: Vec<u32> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    // jump/if: (op index, absolute target)
    let mut jumps: Vec<(u32, usize)> = Vec::new();
    let end = end.min(entire.len());
    let mut pos = start;
    let mut stop = false;
    while pos < end && !stop {
        if ops.len() >= MAX_OPS || ops.try_reserve(1).is_err() || offs.try_reserve(1).is_err() {
            return None;
        }
        let at = pos;
        let opcode = entire[pos];
        let mut op = Op { k: K_BYTES, a: 0, b: 0, x: 0 };
        if opcode < 0x80 {
            if native_simple(opcode) {
                op.k = opcode;
            }
            pos += 1;
        } else {
            let Some(hdr) = entire.get(pos + 1..pos + 3) else {
                // truncated header: the byte interpreter reports it; nothing after it can run
                ops.push(op);
                offs.push(at as u32);
                break;
            };
            let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
            let body_abs = pos + 3;
            let next_plain = body_abs + len;
            match opcode {
                0x96 if next_plain <= entire.len() => {
                    let first = items.len();
                    match parse_push(&entire[body_abs..next_plain], body_abs, cap, &mut items) {
                        Some(n) if n > 0 => {
                            op = Op { k: K_PUSH, a: 0, b: n, x: first as u32 };
                        }
                        _ => items.truncate(first),
                    }
                }
                0x99 | 0x9d if len == 2 && next_plain <= entire.len() => {
                    let rel = i16::from_le_bytes([entire[body_abs], entire[body_abs + 1]]) as isize;
                    // Reader::seek: position after the action + offset, clamped to the body (negative wraps -> end).
                    let t = next_plain as isize + rel;
                    let target = if t < 0 { entire.len() } else { (t as usize).min(entire.len()) };
                    if jumps.try_reserve(1).is_err() {
                        return None;
                    }
                    jumps.push((ops.len() as u32, target));
                    op.k = if opcode == 0x99 { K_JUMP } else { K_IF };
                }
                0x87 if len == 1 && next_plain <= entire.len() => {
                    op = Op { k: K_STOREREG, a: entire[body_abs], b: 0, x: 0 };
                }
                _ => {}
            }
            if op.k == K_BYTES {
                // Where the byte interpreter's reader stops after this action (sub-blocks of DefineFunction, Try and
                // With included). A read error ends the run there, so nothing after it is decoded.
                let mut r = swf::avm1::read::Reader::new(&entire[at..], 0);
                match r.read_action() {
                    Ok(_) => pos = entire.len() - r.get_ref().len(),
                    Err(_) => stop = true,
                }
            } else {
                pos = next_plain;
            }
        }
        ops.push(op);
        offs.push(at as u32);
    }
    let n = ops.len();
    // Jump targets: an op boundary, or at/after the end (implicit return); anything else runs as K_BYTES.
    for &(i, target) in &jumps {
        let i = i as usize;
        if target >= end {
            ops[i].x = n as u32;
        } else if let Ok(j) = offs.binary_search(&(target as u32)) {
            ops[i].x = j as u32;
        } else {
            ops[i].k = K_BYTES;
        }
    }
    // Fused heads (the component ops stay in place).
    for i in 0..n {
        if i + 1 >= n {
            continue;
        }
        match (ops[i].k, ops[i + 1].k) {
            (0x12, K_IF) => {
                ops[i] = Op { k: K_NOT_IF, a: 0, b: 0, x: ops[i + 1].x };
                continue;
            }
            (K_STOREREG, 0x17) => {
                ops[i].k = K_STOREREG_POP;
                continue;
            }
            (K_PUSH, 0x0b | 0x0c | 0x0d | 0x47 | 0x48 | 0x67 | 0x49)
                if (ops[i + 1].k != 0x49 || crate::wiiflash_m143_pcode::m144_eq_on())
                    && ops[i].b == 1 && matches!(items[ops[i].x as usize], Item::Num(_) | Item::Reg(_)) =>
            {
                ops[i].k = K_PUSH_ARITH;
                ops[i].a = ops[i + 1].k;
                continue;
            }
            _ => {}
        }
        if ops[i].k != K_PUSH {
            continue;
        }
        let (first, cnt) = (ops[i].x as usize, ops[i].b as usize);
        let last = items[first + cnt - 1];
        if !matches!(last, Item::Const(_)) || cnt > cap {
            continue;
        }
        match ops[i + 1].k {
            0x4e if cnt >= 2 && matches!(items[first + cnt - 2], Item::Reg(_)) => ops[i].k = K_PUSH_GM,
            0x4e => ops[i].k = K_PUSH_GM2,
            0x1c => {
                ops[i].k = K_PUSH_GV;
                if i + 3 < n
                    && ops[i + 2].k == K_PUSH
                    && ops[i + 2].b == 1
                    && matches!(items[ops[i + 2].x as usize], Item::Const(_))
                    && ops[i + 3].k == 0x4e
                {
                    ops[i].a = 1;
                }
            }
            _ => {}
        }
    }
    let fallback = ops.iter().filter(|o| o.k == K_BYTES).count();
    // Mission 146 (B2): GetMember sites (a = 1 marks one; nothing else reads a payload-less op's a/x).
    let mut sites = 0u32;
    for op in ops.iter_mut() {
        if op.k == 0x4e || op.k == 0x1c || op.k == 0x4f {
            op.a = 1;
            op.x = sites;
            sites += 1;
        }
    }
    // Mission 146: the stream budget counts what M145 counted; the M146 hint fields (header only; tables have their own
    // cap) are left out, so the same streams fit as in M145 (with them, SM63 went from 524 to 631 builds at a full budget).
    let m146_fields = std::mem::size_of::<std::cell::OnceCell<Box<[crate::wiiflash_m146::Hint]>>>() + 8;
    let bytes = n * (std::mem::size_of::<Op>() + 4) + items.len() * std::mem::size_of::<Item>()
        + std::mem::size_of::<Stream>().saturating_sub(m146_fields);
    if LIVE_BYTES.load(Relaxed) + bytes > budget() {
        LAST_NEED.store(bytes, Relaxed);
        return Some(Err(Refused::Budget));
    }
    // Exact-size boxes (shrink: one reallocation each, the Vec growth slack is not kept).
    let ops = ops.into_boxed_slice();
    let offs = offs.into_boxed_slice();
    let items = items.into_boxed_slice();
    let live = LIVE_BYTES.load(Relaxed) + bytes;
    LIVE_BYTES.store(live, Relaxed);
    if live > PEAK_BYTES.load(Relaxed) {
        PEAK_BYTES.store(live, Relaxed);
    }
    COUNTS[C_OPS].store(COUNTS[C_OPS].load(Relaxed).wrapping_add(n as u32), Relaxed);
    COUNTS[C_FALLBACK_OPS].store(COUNTS[C_FALLBACK_OPS].load(Relaxed).wrapping_add(fallback as u32), Relaxed);
    Some(Ok(Stream { ops, offs, items, bytes: std::cell::Cell::new(bytes), native: Default::default(), hints: Default::default(), sites, hint_runs: std::cell::Cell::new(0) }))
}

struct Slot {
    body: Weak<Vec<u8>>,
    start: u32,
    end: u32,
    /// Starts seen; u32::MAX = never build (refused once).
    runs: u32,
    /// Stream runs since the last sweep.
    hits: u32,
    stream: Option<Rc<Stream>>,
    /// Mission 147 (E2): budget refusals of this block, and the stream bytes it needed at the last one
    fails: u8,
    need: u32,
}

impl Slot {
    const EMPTY: Slot = Slot { body: Weak::new(), start: 0, end: 0, runs: 0, hits: 0, stream: None, fails: 0, need: 0 };
}

/// Per-player cache of streams (a field of `Avm1`).
pub struct Cache {
    slots: Vec<Slot>,
    /// Most recently hit way per set.
    mru: Vec<u8>,
    seen_gen: u32,
    /// Mission 147 (E2): stream runs (C_RUNS) at the last sweep
    swept_at: u32,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

impl Cache {
    pub const fn new() -> Self {
        Cache { slots: Vec::new(), mru: Vec::new(), seen_gen: 0, swept_at: 0 }
    }

    fn clear(&mut self) {
        self.slots = Vec::new();
        self.mru = Vec::new();
    }

    /// The stream for `code` (built now when this is its HOT-th start), or None (byte interpreter).
    #[inline]
    pub fn lookup(&mut self, code: &crate::tag_utils::SwfSlice, cap: usize) -> Option<Rc<Stream>> {
        let now_gen = RELEASE_GEN.load(Relaxed);
        if now_gen != self.seen_gen {
            self.seen_gen = now_gen;
            self.clear();
        }
        if self.slots.is_empty() {
            if HOLD.load(Relaxed) || !self.alloc() {
                return None;
            }
        }
        let body = code.wiiflash_m143_body();
        let p = Arc::as_ptr(body);
        let (start, end) = (code.start as u32, code.end as u32);
        let h = (p as usize >> 4) ^ (code.start.wrapping_mul(0x9E37_79B9) >> 7) ^ code.start;
        let set = h & (SETS - 1);
        let base = set * WAYS;
        for w in 0..WAYS {
            let s = &mut self.slots[base + w];
            if s.start == start && s.end == end && std::ptr::eq(s.body.as_ptr(), p) {
                self.mru[set] = w as u8;
                if let Some(st) = &s.stream {
                    s.hits = s.hits.wrapping_add(1);
                    return Some(st.clone());
                }
                if s.runs == u32::MAX {
                    return None;
                }
                s.runs += 1;
                let pace = M147_PACE.load(Relaxed);
                let hot = if end - start > BIG { HOT_BIG } else { HOT };
                let hot = if pace { hot << s.fails.min(10) } else { hot };
                if s.runs < hot || HOLD.load(Relaxed) {
                    return None;
                }
                let (fails, need) = (s.fails, s.need as usize);
                // Mission 147 (E2): a sweep is due only after enough stream runs since the last one
                let sweep_due = !pace || {
                    let since = COUNTS[C_RUNS].load(Relaxed).wrapping_sub(self.swept_at);
                    since >= SWEEP_MIN_RUNS.max((LIVE_BYTES.load(Relaxed) / 64) as u32)
                };
                if pace && fails > 0 && LIVE_BYTES.load(Relaxed) + need > budget() && !sweep_due {
                    count(C_SKIPPED);
                    let s = &mut self.slots[base + w];
                    s.runs = 0;
                    return None;
                }
                count(C_BUILDS);
                let mut r = build(code.entire_data(), code.start, code.end, cap);
                if r.as_ref().err() == Some(&Refused::Budget) {
                    if sweep_due {
                        self.sweep();
                        r = build(code.entire_data(), code.start, code.end, cap);
                    } else {
                        count(C_SWEEP_HELD);
                    }
                }
                let s = &mut self.slots[base + w];
                match r {
                    Ok(st) => {
                        let st = Rc::new(st);
                        s.stream = Some(st.clone());
                        s.hits = 1;
                        s.fails = 0;
                        return Some(st);
                    }
                    Err(why) => {
                        count(C_BUILD_FAIL);
                        // over budget: counted again from zero (a later sweep may make room); otherwise never
                        s.runs = if why == Refused::Budget { 0 } else { u32::MAX };
                        if why == Refused::Budget {
                            s.fails = s.fails.saturating_add(1);
                            s.need = LAST_NEED.load(Relaxed).min(u32::MAX as usize) as u32;
                        }
                        return None;
                    }
                }
            }
        }
        // Miss: an empty (or dead) way first, then a way without a stream (the one not hit last first); when both ways
        // hold streams, the one not hit last is replaced only at the second miss in this set without a hit in between
        // (bit 7 of mru = one miss seen; a hit clears it): a block that runs once does not evict a hot stream.
        let lru = 1 - (self.mru[set] & 1) as usize;
        let w = match (0..WAYS).find(|&w| self.slots[base + w].body.strong_count() == 0 && self.slots[base + w].stream.is_none()) {
            Some(w) => w,
            None if self.slots[base + lru].stream.is_none() => lru,
            None if self.slots[base + 1 - lru].stream.is_none() => 1 - lru,
            None if self.mru[set] & 0x80 == 0 => {
                self.mru[set] |= 0x80;
                count(C_DEFERRED);
                return None;
            }
            None => lru,
        };
        let s = &mut self.slots[base + w];
        if s.stream.is_some() {
            count(C_EVICT);
        }
        *s = Slot { body: Arc::downgrade(body), start, end, runs: 1, hits: 0, stream: None, fails: 0, need: 0 };
        self.mru[set] = w as u8;
        count(C_INSTALL);
        None
    }

    /// Budget full: drops every stream that has not run since the last sweep (their blocks count their starts again).
    #[cold]
    #[inline(never)]
    fn sweep(&mut self) {
        count(C_SWEEPS);
        self.swept_at = COUNTS[C_RUNS].load(Relaxed);
        for s in &mut self.slots {
            if s.stream.is_some() {
                if s.hits == 0 {
                    s.stream = None;
                    s.runs = 0;
                    count(C_SWEPT);
                } else {
                    s.hits = 0;
                }
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn alloc(&mut self) -> bool {
        let mut slots = Vec::new();
        let mut mru = Vec::new();
        if slots.try_reserve_exact(SETS * WAYS).is_err() || mru.try_reserve_exact(SETS).is_err() {
            return false;
        }
        slots.extend((0..SETS * WAYS).map(|_| Slot::EMPTY));
        mru.resize(SETS, 0);
        self.slots = slots;
        self.mru = mru;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops_of(code: &[u8]) -> Stream {
        build(code, 0, code.len(), 8).ok().unwrap()
    }

    #[test]
    fn m143_decodes_push_jump_and_fallbacks() {
        // Push "a\0"-string, const 3, reg 1, int 7, double; GetVariable; If -> end; ConstantPool (fallback); End
        let mut code = vec![0x96];
        let body: Vec<u8> = [&[0u8, b'a', 0][..], &[8, 3], &[4, 1], &[7, 7, 0, 0, 0], &[6, 0, 0, 0xf0, 0x3f, 0, 0, 0, 0]].concat();
        code.extend_from_slice(&(body.len() as u16).to_le_bytes());
        code.extend_from_slice(&body);
        code.push(0x1c);
        code.extend_from_slice(&[0x9d, 2, 0, 0x08, 0x00]); // If +8 -> past the end
        code.extend_from_slice(&[0x88, 3, 0, 1, 0, 0]); // ConstantPool ["" ]
        code.push(0x00);
        let s = ops_of(&code);
        assert_eq!(s.ops.len(), 5);
        assert_eq!(s.ops[0].k, K_PUSH);
        assert_eq!(s.ops[0].b, 5);
        assert_eq!(&s.items[..], &[Item::Str(4, 1), Item::Const(3), Item::Reg(1), Item::Num(7.0), Item::Num(1.0)]);
        assert_eq!(s.ops[1].k, 0x1c);
        assert_eq!(s.ops[2].k, K_IF);
        assert_eq!(s.ops[2].x, 5); // end of block
        assert_eq!(s.ops[3].k, K_BYTES);
        assert_eq!(s.ops[4].k, 0x00);
        assert_eq!(s.op_at(s.offs[3] as usize), Some(3));
    }

    #[test]
    fn m143_jump_into_action_middle_is_fallback() {
        // Jump -1 lands inside its own record: K_BYTES. Jump 0 -> the next action (op boundary).
        let code = [0x99, 2, 0, 0xff, 0xff, 0x99, 2, 0, 0, 0, 0x17];
        let s = ops_of(&code);
        assert_eq!(s.ops[0].k, K_BYTES);
        assert_eq!(s.ops[1].k, K_JUMP);
        assert_eq!(s.ops[1].x, 2);
    }

    #[test]
    fn m143_fused_heads_are_marked() {
        // Push reg 1, const 2; GetMember / Push const 0; GetVariable; Push const 1; GetMember
        let code = [0x96, 4, 0, 4, 1, 8, 2, 0x4e, 0x96, 2, 0, 8, 0, 0x1c, 0x96, 2, 0, 8, 1, 0x4e];
        let s = ops_of(&code);
        assert_eq!(s.ops[0].k, K_PUSH_GM);
        assert_eq!(s.ops[2].k, K_PUSH_GV);
        assert_eq!(s.ops[2].a, 1);
        assert_eq!(s.ops[4].k, K_PUSH_GM2); // const + GetMember on the value below (M143 A3)
        // Not + If; StoreRegister + Pop; Push number + Add2
        let code = [0x12, 0x9d, 2, 0, 0, 0, 0x87, 1, 0, 3, 0x17, 0x96, 5, 0, 7, 1, 0, 0, 0, 0x47];
        let s = ops_of(&code);
        assert_eq!(s.ops[0].k, K_NOT_IF);
        assert_eq!(s.ops[2].k, K_STOREREG_POP);
        assert_eq!(s.ops[4].k, K_PUSH_ARITH);
        assert_eq!(s.ops[4].a, 0x47);
        // malformed push (unknown tag) -> fallback; a truncated string -> fallback
        let s = ops_of(&[0x96, 2, 0, 0x33, 0, 0x17]);
        assert_eq!(s.ops[0].k, K_BYTES);
        let s = ops_of(&[0x96, 2, 0, 0, b'x', 0x17]);
        assert_eq!(s.ops[0].k, K_BYTES);
    }

    #[test]
    fn m144_push_register_equals_is_fused() {
        // Push register 1 + Equals2 -> one fused head (component ops kept); with the switch off it stays a Push
        let s = ops_of(&[0x96, 2, 0, 4, 1, 0x49]);
        assert_eq!(s.ops[0].k, K_PUSH_ARITH);
        assert_eq!(s.ops[0].a, 0x49);
        assert_eq!(s.ops[1].k, 0x49);
        M144_EQ.store(false, Relaxed);
        let s = ops_of(&[0x96, 2, 0, 4, 1, 0x49]);
        M144_EQ.store(true, Relaxed);
        assert_eq!(s.ops[0].k, K_PUSH);
    }

    #[test]
    fn m143_cap_and_defines_skip_bodies() {
        // 9 values > cap 8 -> fallback; DefineFunction with a 1-byte body is skipped as one action
        let mut code = vec![0x96, 9, 0];
        code.extend_from_slice(&[3; 9]);
        code.extend_from_slice(&[0x9b, 6, 0, b'f', 0, 0, 0, 1, 0, 0x17, 0x4c]);
        let s = ops_of(&code);
        assert_eq!(s.ops[0].k, K_BYTES);
        assert_eq!(s.ops[1].k, K_BYTES);
        assert_eq!(s.ops.len(), 3);
        assert_eq!(s.ops[2].k, 0x4c);
    }
}
