//! Mission 146: switches (empty files in SD:/wiiflash/ or Developer Settings; PC harness env vars) and export lines.
//!   m146-off.txt         every change below off at once (= beta 1.45); PC: WIIFLASH_M146_OFF
//!   m146-loc-off.txt   A: localized display-list invalidation OFF (= M145: every child-list / name / depth / parent
//!                      change anywhere bumps one global epoch that invalidates every cached clip lookup)
//!   m146-site-off.txt  B: per-site GetMember index hints OFF
//!   m146-dl-off.txt    G: GX display lists for hot cached shape draws OFF
//!   m146-keyed-off.txt E4: exact texture codes kept across loads of the same SWF content OFF
//!   m146-glowlut-off.txt I2: per-glow colour tables in the glow composite OFF
//!   m146-tileown-off.txt J2: tiled (> 1024) BitmapData draws render their own region only OFF
//!   m146-tilerows-off.txt J3: CPU read-backs of tiled bitmaps decode code tiles per block row OFF
//!   m146-button-off.txt H: exact "no button handler" cache for mouse picking OFF
//!   m146-clock-off.txt K: libogc's monotonic clock conversion (two 64-bit divisions per Instant::now) instead of
//!                      the division-free one (host.c, Wii only)
//! PC: WIIFLASH_M146_LOC_OFF, WIIFLASH_M146_SITE_OFF, WIIFLASH_M146_BUTTON_OFF, WIIFLASH_M146_KEYED_OFF, WIIFLASH_M146_GLOWLUT_OFF, WIIFLASH_M146_TILEOWN_OFF, WIIFLASH_M146_TILEROWS_OFF, WIIFLASH_M146_DL_OFF, WIIFLASH_M146_DL_PCVERIFY (lists built on the
//! PC too and every use checked by decoding it).
use std::sync::atomic::Ordering::Relaxed;

use ruffle_core::wiiflash_m146 as m146;

pub fn read_env() {
    m146::LOC.store((std::env::var_os("WIIFLASH_M146_LOC_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    m146::SITE.store((std::env::var_os("WIIFLASH_M146_SITE_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    m146::BUTTON.store((std::env::var_os("WIIFLASH_M146_BUTTON_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    wiiflash_gx::m143tex::KEYED_ON.store((std::env::var_os("WIIFLASH_M146_KEYED_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    wiiflash_gx::filters::M146_GLOW_LUT.store((std::env::var_os("WIIFLASH_M146_GLOWLUT_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    wiiflash_gx::backend::M146_TILE_OWN.store((std::env::var_os("WIIFLASH_M146_TILEOWN_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    wiiflash_gx::backend::M146_TILE_ROWS.store((std::env::var_os("WIIFLASH_M146_TILEROWS_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    wiiflash_gx::backend::m146dl::ON.store((std::env::var_os("WIIFLASH_M146_DL_OFF").is_none() && std::env::var_os("WIIFLASH_M146_OFF").is_none()), Relaxed);
    wiiflash_gx::backend::m146dl::PCVERIFY.store(std::env::var_os("WIIFLASH_M146_DL_PCVERIFY").is_some(), Relaxed);
    #[cfg(not(target_os = "rvl-ios"))]
    ruffle_core::wiiflash_m146::census::ON.store(std::env::var_os("WIIFLASH_M146_SITES").is_some(), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    // Mission 146 (DS1): m146-off.txt = every M146 change off (= beta 1.45)
    let all = crate::devcfg::marker_in(dir, "m146-off.txt");
    m146::LOC.store(!(all || crate::devcfg::marker_in(dir, "m146-loc-off.txt")), Relaxed);
    m146::SITE.store(!(all || crate::devcfg::marker_in(dir, "m146-site-off.txt")), Relaxed);
    m146::BUTTON.store(!(all || crate::devcfg::marker_in(dir, "m146-button-off.txt")), Relaxed);
    wiiflash_gx::m143tex::KEYED_ON.store(!(all || crate::devcfg::marker_in(dir, "m146-keyed-off.txt")), Relaxed);
    wiiflash_gx::filters::M146_GLOW_LUT.store(!(all || crate::devcfg::marker_in(dir, "m146-glowlut-off.txt")), Relaxed);
    wiiflash_gx::backend::M146_TILE_OWN.store(!(all || crate::devcfg::marker_in(dir, "m146-tileown-off.txt")), Relaxed);
    wiiflash_gx::backend::M146_TILE_ROWS.store(!(all || crate::devcfg::marker_in(dir, "m146-tilerows-off.txt")), Relaxed);
    wiiflash_gx::backend::m146dl::ON.store(!(all || crate::devcfg::marker_in(dir, "m146-dl-off.txt")), Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wiiflash_m146_clock_selftest();
        wiiflash_m146_clock_set(!(all || crate::devcfg::marker_in(dir, "m146-clock-off.txt")) as i32);
    }
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m146_clock_set(on: i32);
    fn wiiflash_m146_clock_stats(out: *mut u32);
    fn wiiflash_m146_clock_selftest();
}

/// Mission 146 (K): monotonic clock line (Wii): calls converted, self-test values / mismatches, other clocks.
fn clock_line() -> String {
    #[cfg(target_os = "rvl-ios")]
    {
        let mut c = [0u32; 6];
        unsafe { wiiflash_m146_clock_stats(c.as_mut_ptr()) };
        return format!(" | monotonic clock without 64-bit division: calls {}, self-test {} values {} mismatches, same base as libogc {} of {}, other clocks {}", c[0], c[1], c[2], c[4] - c[5], c[4], c[3]);
    }
    #[cfg(not(target_os = "rvl-ios"))]
    String::new()
}

/// The export / harness line.
pub fn line() -> String {
    use std::sync::atomic::Ordering::Relaxed as R;
    format!("{} | {}{} | {} | glow tables {} | tiled draws own region {} (narrowed {}) | tiled read-backs by block row {} (done {})", m146::line(), wiiflash_gx::backend::m146dl::line(),
        clock_line(), wiiflash_gx::m143tex::keyed_line(), wiiflash_gx::filters::M146_GLOW_LUT.load(R) as u8,
        wiiflash_gx::backend::M146_TILE_OWN.load(R) as u8, wiiflash_gx::backend::M146_TILE_OWN_N.load(R),
        wiiflash_gx::backend::M146_TILE_ROWS.load(R) as u8, wiiflash_gx::backend::M146_TILE_ROWS_N.load(R))
}
