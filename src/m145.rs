//! Mission 145: performance switches (empty files in SD:/wiiflash/ or Developer Settings; PC harness env vars).
//!   m145-native-on.txt      B: native PowerPC AVM1 code for hot predecoded streams (OPT-IN: no gain measured in
//!                           Dolphin on SM63, see notes/M145_JOURNAL.md; default off = M144 interpreter)
//!   m145-lookup-big-on.txt     C: OPT-IN M112 lookup cache of 4,096 slots (224 KiB) instead of 1,024 (56 KiB, = M144):
//!                           Dolphin -0.2 ms/loop on SM63, but Dolphin does not model the Wii's L2 cache (owner A/B)
//! PC: WIIFLASH_M145_LOOKUP_BIG, WIIFLASH_M145_NATIVE_ON (WIIFLASH_M145_NATIVE_OFF wins), WIIFLASH_M145_NATIVE_HOT=<runs>, WIIFLASH_M145_NATIVE_KIB=<code budget>.
use std::sync::atomic::Ordering::Relaxed;

use ruffle_core::wiiflash_m145_native as nat;

pub fn read_env() {
    lookup_big(std::env::var_os("WIIFLASH_M145_LOOKUP_BIG").is_some());
    nat::ON.store(std::env::var_os("WIIFLASH_M145_NATIVE_ON").is_some() && std::env::var_os("WIIFLASH_M145_NATIVE_OFF").is_none(), Relaxed);
    if let Some(h) = std::env::var("WIIFLASH_M145_NATIVE_HOT").ok().and_then(|v| v.parse::<u32>().ok()) {
        nat::HOT.store(h.max(1), Relaxed);
    }
    if let Some(k) = std::env::var("WIIFLASH_M145_NATIVE_KIB").ok().and_then(|v| v.parse::<u32>().ok()) {
        nat::BUDGET.store(k.max(4) << 10, Relaxed);
    }
}

fn lookup_big(on: bool) {
    use ruffle_core::wiiflash_m112 as ic;
    ic::WANT_BITS.store(if on { ic::N_BITS_BIG } else { ic::N_BITS_DEFAULT }, Relaxed);
}

pub fn read_switches_in(dir: &str) {
    lookup_big(crate::devcfg::marker_in(dir, "m145-lookup-big-on.txt"));
    nat::ON.store(crate::devcfg::marker_in(dir, "m145-native-on.txt"), Relaxed);
}

/// The export / harness line.
pub fn line() -> String {
    format!("lookup cache {} KiB | {}", ruffle_core::wiiflash_m112::table_bytes() >> 10, nat::line())
}
