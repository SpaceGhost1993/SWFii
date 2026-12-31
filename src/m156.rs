//! Mission 156: switch (default on; read at boot like the older ones).
//!   m156-off.txt   every M156 change that has a switch off (= beta 1.55.2, except corrected crashes); PC WIIFLASH_M156_OFF
//!   m156-short-off.txt   loops that turn only a few times per call stay interpreted; PC WIIFLASH_M156_SHORT_OFF
//!   m156-calls-off.txt   compiled loops call methods through the interpreter's op again; PC WIIFLASH_M156_CALLS_OFF
//!   m156-setslot-off.txt compiled code writes every slot through the helper; PC WIIFLASH_M156_SETSLOT_OFF
//!   m156-lean-off.txt    hot small methods stay interpreted; PC WIIFLASH_M156_LEAN_OFF
//!   m156-gradient-off.txt   gradient textures baked as in beta 1.55.2 (same bytes); PC WIIFLASH_M156_GRADIENT_OFF
//!   m156-gradtrim-off.txt   gradient textures are not trimmed when memory gets short; PC WIIFLASH_M156_GRADTRIM_OFF
//!   m156-vectors-off.txt   number vectors keep 16-byte elements; PC WIIFLASH_M156_VECTORS_OFF
//!   m156-lend-off.txt      a game's small-block pages do not lend bigger blocks; PC WIIFLASH_M156_LEND_OFF
//!   m156-abcpack-off.txt   the program of a game stays uncompressed in memory; PC WIIFLASH_M156_ABCPACK_OFF
//!   m156-bindata-off.txt   embedded data of a SWF stays uncompressed in memory; PC WIIFLASH_M156_BINDATA_OFF
//!   m156-rtpack-off.txt    idle Stage3D render targets stay unpacked; PC WIIFLASH_M156_RTPACK_OFF
//! PC only: WIIFLASH_M156_LOOPS_KIB=<n> code area of the loop compiler.
use ruffle_core::wiiflash_m128_jit as j;
use std::sync::atomic::Ordering::Relaxed;

fn set(off: impl Fn(&str) -> bool) {
    let on = !off("m156-off");
    let is = |n: &str| on && !off(n);
    ruffle_core::wiiflash_m156::ARGS.store(on, Relaxed);
    ruffle_core::wiiflash_m156::LAZY_PROTOS.store(on, std::sync::atomic::Ordering::Relaxed);
    wiiflash_gx::texels::M156_GRAD.store(is("m156-gradient-off"), Relaxed);
    wiiflash_gx::backend::m156g::ON.store(is("m156-gradtrim-off"), Relaxed);
    ruffle_core::wiiflash_m156::TYPED_VECTORS.store(is("m156-vectors-off"), Relaxed);
    swf::wiiflash_pack::ON.store(is("m156-bindata-off"), Relaxed);
    swf::wiiflash_pack::ABC_ON.store(is("m156-abcpack-off"), Relaxed);
    crate::m124pool::LEND.store(is("m156-lend-off"), Relaxed);
    wiiflash_gx::rtpack::ON.store(is("m156-rtpack-off"), Relaxed);
    let short = is("m156-short-off");
    j::SHORT_ON.store(short, Relaxed);
    j::CALLS_ON.store(is("m156-calls-off"), Relaxed);
    j::SET_INLINE.store(is("m156-setslot-off"), Relaxed);
    // TRIED - NO GAIN (Dolphin, same binary): compiled small methods cost Crossover 3.5 % and give Run 3 nothing; opt-in
    j::LEAN_ON.store(on && off("m156-lean-on"), Relaxed);
    // Run 3, levels 10-12: 190 KB of code with the short loops (118 KB without them: the 96 KiB area was refilled 28 times
    // in the owner's levels 1-10)
    j::LOOPS_BUDGET.store(if short { 224 << 10 } else { 96 << 10 }, Relaxed);
}
pub fn read_env() {
    set(|n| std::env::var_os(format!("WIIFLASH_{}", n.to_uppercase().replace('-', "_"))).is_some());
    if let Some(k) = std::env::var("WIIFLASH_M156_LOOPS_KIB").ok().and_then(|v| v.parse::<u32>().ok()) {
        j::LOOPS_BUDGET.store(k << 10, Relaxed);
    }
    if let Some(n) = std::env::var("WIIFLASH_M156_RTPACK_IDLE").ok().and_then(|v| v.parse::<u32>().ok()) {
        wiiflash_gx::rtpack::IDLE.store(n, Relaxed);
    }
}
pub fn read_switches_in(dir: &str) {
    set(|n| crate::devcfg::marker_in(dir, &format!("{n}.txt")));
}
/// The report line.
pub fn line() -> String {
    let m = |t: usize, i: usize| j::SHORT_METHODS[t][i].load(Relaxed);
    ruffle_core::wiiflash_m156::line() + " | " + &swf::wiiflash_pack::line() + " | " + &wiiflash_gx::backend::m156g::line() + " | " + &wiiflash_gx::rtpack::line()
        + &format!(
            " | glyph pictures left to triangles for lack of memory {} | radial gradients baked from the table {} | methods with short loops compiled {} (given up {}), small methods {} (given up {}) | calls from compiled code {} direct, {} through the interpreter | slot writes compiled inline {}",
            wiiflash_gx::m113::REFUSED.load(Relaxed), wiiflash_gx::texels::M156_GRAD_BAKES.load(Relaxed), m(0, 0), m(0, 1), m(1, 0), m(1, 1), j::CALLS_DONE[0].get(), j::CALLS_DONE[1].get(), j::SET_SITES.load(Relaxed)
        )
}
