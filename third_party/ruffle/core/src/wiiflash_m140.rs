//! WiiFlash Mission 140 (see the experiment's src/m140.rs).

/// A: application-lifetime library statics built lazily on first use (regexes): built at start-up instead, so they lie
/// with the other start-up allocations and not in a game's heap.
pub fn warm_statics() {
    ruffle_common::xml::wiiflash_m140_warm();
    // Mission 150 (E): the Nellymoser decoder's process-wide MDCT plan (nellymoser_rs `static MDCT: Lazy<Arc<dyn Mdct>>`,
    // rustdct twiddle tables in ~20 small blocks) was built at a game's first Nellymoser sound, at the top of that game's
    // heap, and pinned it after unload (SSF: 82 KiB live held 33 MB of MEM2). Built here, before any game, it lives in
    // the boot heap. Switch: crate::wiiflash_m150::WARM_NELLY (m150-off.txt).
    #[cfg(feature = "nellymoser")]
    if crate::wiiflash_m150::WARM_NELLY.load(std::sync::atomic::Ordering::Relaxed) {
        drop(nellymoser_rs::Decoder::new(std::io::empty(), 44100));
    }
}

/// Mission 140 (B): AVM1 fast paths (exact; switch m140-avm1-off.txt / WIIFLASH_M140_AVM1_OFF): SetMember/SetVariable
/// of an existing plain key with one lookup.
pub static B_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
#[inline(always)]
pub fn set_on() -> bool {
    B_SET.load(std::sync::atomic::Ordering::Relaxed)
}
