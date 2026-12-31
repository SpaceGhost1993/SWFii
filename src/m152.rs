//! Mission 152 switches and export line. Runtime switches (empty files in SD:/wiiflash/; PC: environment variables):
//!   m152-off.txt          every M152 change off (= beta 1.51.1); PC WIIFLASH_M152_OFF
//!   m152-span-off.txt     one-colour triangles of CPU draws (BitmapData.draw) pixel by pixel again; WIIFLASH_M152_SPAN_OFF
//!   m152-cull-off.txt     tiled BitmapData.draw runs every triangle for every cell again; WIIFLASH_M152_CULL_OFF
//!   m152-thin-off.txt     thin one-colour triangles interpolate their colour per pixel again; WIIFLASH_M152_THIN_OFF
//!   m152-tex-off.txt      gradient and bitmap fills of CPU draws pixel by pixel again; WIIFLASH_M152_TEX_OFF
//!   m152-shapes-off.txt   a shape left incomplete by a refused allocation stays so in a BitmapData.draw; WIIFLASH_M152_SHAPES_OFF
//!   m152-bands-off.txt    BitmapData.draw needs whole-bitmap buffers again; WIIFLASH_M152_BANDS_OFF
//!   m152-cells-off.txt    tiled BitmapData.draw re-encodes cells it did not change again; WIIFLASH_M152_CELLS_OFF
//!   m152-episodes-off.txt no loading-episode lines in the session log (src/m152t.rs); WIIFLASH_M152_EPISODES_OFF
//!   m152-handoff-off.txt  the clean restart's IOS steps run without deadlines again (host.c); Wii only
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    wiiflash_gx::soft::m152::SPAN_ON.store(all && !off("span"), Relaxed);
    wiiflash_gx::soft::m152::CULL_ON.store(all && !off("cull"), Relaxed);
    wiiflash_gx::soft::m152::THIN_ON.store(all && !off("thin"), Relaxed);
    wiiflash_gx::soft::m152::TEX_ON.store(all && !off("tex"), Relaxed);
    ruffle_render::backend::WIIFLASH_M152_SHAPES.store(all && !off("shapes"), Relaxed);
    wiiflash_gx::backend::m152_band::BANDS_ON.store(all && !off("bands"), Relaxed);
    crate::m152t::ON.store(all && !off("episodes"), Relaxed);
    wiiflash_gx::soft::m152::CELLS_ON.store(all && !off("cells"), Relaxed);
}

pub fn read_env() {
    apply(&|n| std::env::var_os(if n.is_empty() { "WIIFLASH_M152_OFF".to_string() } else { format!("WIIFLASH_M152_{}_OFF", n.to_uppercase()) }).is_some());
}

pub fn read_switches_in(dir: &str) {
    let off = |n: &str| crate::devcfg::marker_in(dir, &if n.is_empty() { "m152-off.txt".to_string() } else { format!("m152-{n}-off.txt") });
    apply(&off);
    #[cfg(target_os = "rvl-ios")]
    {
        unsafe extern "C" { static mut wiiflash_m152_handoff_on: u32; }
        unsafe { wiiflash_m152_handoff_on = (!off("") && !off("handoff")) as u32 };
        // Development builds only (host.c ignores it elsewhere): hand-off step K (1..9, m116::HO_NAMES) never returns
        if crate::m1161::TEST_HOOK {
            unsafe extern "C" { fn wiiflash_m152_set_test_hang(step: u32); }
            for k in 1..=crate::m116::HO_NAMES.len() {
                if crate::devcfg::marker_in(dir, &format!("m152-test-hang-{k}.txt")) {
                    unsafe { wiiflash_m152_set_test_hang(k as u32) };
                }
            }
        }
    }
}

pub fn line() -> String {
    format!("m152: {} | {} | drawing dropped {} | {}", wiiflash_gx::soft::m152::line(), wiiflash_gx::backend::m152_band::line(),
        ruffle_core::wiiflash_m151r::DRAW_DROPPED.load(Relaxed), crate::m152t::live())
}
