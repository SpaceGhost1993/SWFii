//! Mission 100: Rust heap budget derived from what is really reserved, and refusal classification.
//!
//! host.c measures the memory malloc can still give (free inside the heap + MEM1 room + MEM2 room) BEFORE any thread
//! exists and passes `boot - 4 MiB` (M8 reserve "for libogc/libfat/WPAD and C-side allocations"). The thread stacks
//! are malloc'd later from that same memory (libogc: one malloc of stack + 1,256 B control block each), so the 4 MiB
//! reserve was in fact holding the thread stacks: M98 4,096 + 256 + 64 KiB (+3 x 1,256 B) = 4,420 KiB, more than the
//! reserve (Rust's budget was 324 KiB beyond what physically existed); M99 1,024 + 256 + 64 KiB = 1,348 KiB, leaving
//! 2,748 KiB the budget kept from Rust. The owner's M99 SSF FATAL is such a budget refusal (64 KiB gradient bake;
//! newlib still had a 503 KiB block and the GX region a 568 KiB gap; sbrk failures 0; overflow tiers untouched).
//!
//! M100: budget = boot - thread stacks (exact sizes of this run) - C_RESERVE. C_RESERVE covers what Rust does not
//! count: newlib's chunk headers and rounding of Rust blocks (about 8 B each; the M99 FATAL showed ~0.5 MiB of it at
//! ~60,000 small blocks) and C-side allocations after start (libfat file handles, wiiuse on a new Wii Remote, the
//! bridge's sockets). The same formula holds for both stack sizes (m99-stack-off.txt: the 4 MiB stack is charged
//! in full, so its budget is honest instead of over-committed). m100-budget-off.txt (or m100-off.txt) = M99 budget.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// The M8 reserve host.c subtracts from the boot measurement.
pub const HOST_RESERVE: usize = 4 << 20;
/// Memory kept for what the Rust counter does not see (see the module comment).
pub const C_RESERVE: usize = 1 << 20;
/// libogc's per-thread control block, malloc'd together with the stack.
pub const THREAD_BLOCK: usize = 1256;
/// The threads SWFii creates at start with their stack sizes (player, watchdog, audio mixer).
pub const WATCHDOG_STACK: usize = 64 << 10;
pub const AUDIO_STACK: usize = 256 << 10;

pub static ON: AtomicBool = AtomicBool::new(true);
pub static BUDGET_ON: AtomicBool = AtomicBool::new(true);
/// [budget host.c passed, thread stacks charged, C reserve, budget in force] (bytes), for Measure and FATAL.
pub static INFO: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// Thread stacks (with libogc's control blocks) for a player stack of `player` bytes.
pub fn thread_stacks(player: usize) -> usize {
    player + WATCHDOG_STACK + AUDIO_STACK + 3 * THREAD_BLOCK
}

/// The M100 budget from host.c's budget (`boot - HOST_RESERVE`). 0 stays 0 (no budget).
pub fn budget(host_budget: usize, player_stack: usize) -> usize {
    if host_budget == 0 {
        return 0;
    }
    (host_budget + HOST_RESERVE).saturating_sub(thread_stacks(player_stack) + C_RESERVE)
}

/// Apply at start (before the player thread is spawned). Returns the budget in force.
pub fn apply(host_budget: usize, player_stack: usize) -> usize {
    let vals = decide(ON.load(Relaxed) && BUDGET_ON.load(Relaxed), host_budget, player_stack);
    let b = vals[3];
    for (a, v) in INFO.iter().zip(vals) {
        a.store(v, Relaxed);
    }
    crate::set_heap_limit(b);
    b
}

/// [host budget, stacks charged, C reserve, budget in force] for the switch state `on`.
pub fn decide(on: bool, host_budget: usize, player_stack: usize) -> [usize; 4] {
    if !on {
        return [host_budget, 0, 0, host_budget];
    }
    [host_budget, thread_stacks(player_stack), C_RESERVE, budget(host_budget, player_stack)]
}

/// Why the overflow tiers declined (dmaregion::LAST_OVF): tier in bits 8.., reason in bits 0..8.
pub const OVF_TIER_LARGE: usize = 1 << 8;
pub const OVF_TIER_SMALL: usize = 2 << 8;
pub fn ovf_text(code: usize) -> &'static str {
    match code {
        0 => "not tried",
        c if c == OVF_TIER_LARGE | 1 => "large tier off",
        c if c == OVF_TIER_LARGE | 2 => "large: over-aligned",
        c if c == OVF_TIER_LARGE | 3 => "large: no region room",
        c if c == OVF_TIER_SMALL => "small: below minimum",
        c if c == OVF_TIER_SMALL | 1 => "small: over-aligned",
        c if c == OVF_TIER_SMALL | 2 => "small: sharing limit",
        c if c == OVF_TIER_SMALL | 3 => "small: no gap",
        c if c == OVF_TIER_SMALL | 4 => "small: table full",
        c if c == OVF_TIER_SMALL | 5 => "small: last large gap",
        c if c == OVF_TIER_SMALL | 6 => "small tier off",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m100_budget_charges_the_real_stacks() {
        // owner's M96 FATAL: budget 59,359 KiB
        let host = 59_359 << 10;
        let b1 = budget(host, 1 << 20);
        let b4 = budget(host, 4 << 20);
        assert_eq!(thread_stacks(1 << 20), (1024 + 64 + 256) * 1024 + 3 * 1256);
        // 1 MiB stack: + (4096 - 1344 - 1024) KiB - 3 control blocks
        assert_eq!(b1, host + (4096 - 1344 - 1024) * 1024 - 3 * 1256);
        // 4 MiB stack: the stack is charged in full (M98/M99 over-committed it)
        assert_eq!(b4, host - (4416 - 4096 + 1024) * 1024 - 3 * 1256);
        assert_eq!(b1 - b4, 3 << 20, "the 3 MiB of the smaller stack go to Rust, nothing more");
        assert_eq!(budget(0, 1 << 20), 0, "no budget stays no budget");
        assert!(b1 < host + HOST_RESERVE - thread_stacks(1 << 20), "never beyond the measured memory");
    }
    #[test]
    fn m100_off_keeps_the_host_budget() {
        assert_eq!(decide(false, 50 << 20, 1 << 20), [50 << 20, 0, 0, 50 << 20]);
        let d = decide(true, 50 << 20, 4 << 20);
        assert_eq!(d, [50 << 20, thread_stacks(4 << 20), C_RESERVE, budget(50 << 20, 4 << 20)]);
    }
    #[test]
    fn m100_ovf_codes_have_text() {
        for c in [0, OVF_TIER_LARGE | 1, OVF_TIER_LARGE | 2, OVF_TIER_LARGE | 3, OVF_TIER_SMALL, OVF_TIER_SMALL | 6] {
            assert_ne!(ovf_text(c), "?");
        }
    }
}
