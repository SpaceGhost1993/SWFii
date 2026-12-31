//! Mission 96: memory stability across games and inside a game.
//!
//! 1. Session boundaries (switch `m96-session-off.txt`): nothing allocated while a game is loaded may stay allocated
//!    after its unload. On the Wii (newlib dlmalloc, sbrk heap, no compaction) a surviving block that lies above a
//!    game's freed SWF body keeps that body from merging with the free memory around it, so the next large SWF cannot
//!    get one block. Owner's M95 test: Super Smash Flash (24,047 KiB body, FWS) refused after Super Mario 63 with
//!    "largest free block 18889 KiB" = SM63's own uncompressed size (19,342,412 B). The PC lifecycle survivor tracer
//!    (src/bin/lifecycle-m96.rs, M96_SURV) found every block born in a game and alive after its unload:
//!      - ruffle_core mixer.rs M40_LAST: a Weak to the last mixer's PCM cache kept the Arc's 112-byte allocation;
//!      - swf::read M62_WORK: the DefineShape working list (192 KiB after SM63) stayed allocated for the session;
//!      - symphonia's one-time MP3 tables (codec registry, Huffman codebooks; 17 blocks, ~29 KB), built by the first
//!        game that played an MP3;
//!      - futures-executor's per-thread notifier (32 B), created by the first game's loader run;
//!      - Wii only (wii.rs): the audio.txt status lines re-read at game launch after the SWF body was allocated.
//!    `warm_up` (startup) builds the one-time items before any game; `session_end` (unload) frees the per-session
//!    ones; wii.rs re-reads audio.txt before the SWF is loaded.
//! 2. Small requests (switch `m96-small-off.txt`): see `dmaregion` (tiny tier) and `m94` (hard pressure after a held
//!    request).
//! 3. Render submit (switch `m96-submit-off.txt`): the second anti-aliasing pass replays the frame's command list by
//!    reference instead of a deep copy (the M95 SM63 FATAL request: 9,632 B Vec<Command> clone in submit_frame).
//! `m96-off.txt` = all of Mission 96 off (Mission 95 behaviour, including the M95 render fixes still on).
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// Session-boundary rules on (warm-up at startup, release at unload, audio.txt before the SWF).
pub static SESSION: AtomicBool = AtomicBool::new(true);
/// Samples the MP3 warm-up decoded (0 = not run or the decoder refused).
pub static WARM_SAMPLES: AtomicUsize = AtomicUsize::new(0);
/// Bytes the last unload released from session-persistent buffers (swf::read working list).
pub static RELEASED_LAST: AtomicUsize = AtomicUsize::new(0);

pub fn set_session(on: bool) {
    SESSION.store(on, Relaxed);
    ruffle_core::backend::audio::wiiflash_m96::ON.store(on, Relaxed);
}

/// At startup (on the thread that will run the games), before any game: allocate the one-time library items a game
/// would otherwise allocate (MP3 tables, the futures notifier of this thread).
pub fn warm_up() {
    crate::m140::warm_up(); // Mission 140 (A): library statics at start-up (own switch m140-warm-off.txt)
    if !SESSION.load(Relaxed) {
        return;
    }
    let mut ex = ruffle_core::backend::navigator::NullExecutor::new();
    ex.run();
    drop(ex);
    WARM_SAMPLES.store(ruffle_core::backend::audio::wiiflash_m96::warm_up(), Relaxed);
}

/// At unload, after the player, its mixer and the shape cache are gone.
pub fn session_end() {
    if !SESSION.load(Relaxed) {
        return;
    }
    RELEASED_LAST.store(ruffle_core::backend::audio::wiiflash_m96::session_end(), Relaxed);
}

#[cfg(test)]
mod tests {
    #[test]
    fn silent_frame_decodes_to_silence() {
        let f = ruffle_core::backend::audio::wiiflash_m96::silent_mp3_frame();
        assert_eq!(f.len(), 96);
        assert_eq!(&f[..4], &[0xFF, 0xFB, 0x14, 0xC0]);
        let mut data = Vec::new();
        for _ in 0..4 {
            data.extend_from_slice(&f);
        }
        let d = ruffle_core::backend::audio::decoders::Mp3Decoder::new(std::io::Cursor::new(data)).expect("decoder");
        let mut n = 0;
        for s in d {
            assert_eq!(s, [0, 0]);
            n += 1;
        }
        assert!(n >= 1152, "decoded {n} samples");
    }
}
