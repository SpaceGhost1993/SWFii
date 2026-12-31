//! Mission 154 switches and export line (loading: BitmapData.draw of large vector art).
//! Runtime switches (empty files in SD:/wiiflash/; PC: environment variables):
//!   m154-off.txt        every M154 change off (= beta 1.53); PC WIIFLASH_M154_OFF
//!   m154-boxes-off.txt  triangle boxes of a windowed draw are limited to 123,000 triangles again; WIIFLASH_M154_BOXES_OFF
//!   m154-tri-off.txt    one-colour triangles take the 1.52 path again; WIIFLASH_M154_TRI_OFF
//!   m154-tex-off.txt    gradient and bitmap fills take the 1.52 path again; WIIFLASH_M154_TEX_OFF
//!   m154-draws-off.txt  no attribution of slow draws; WIIFLASH_M154_DRAWS_OFF
//!   m154-sqrt-off.txt   square roots from the library again (Wii only; same results, slower)
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    wiiflash_gx::soft::m152::BIG_ON.store(all && !off("boxes"), Relaxed);
    wiiflash_gx::soft::m152::m154::TRI_ON.store(all && !off("tri"), Relaxed);
    wiiflash_gx::soft::m152::m154::TEX_FAST.store(all && !off("tex"), Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe { wiiflash_m154_sqrt_set((all && !off("sqrt")) as i32) };
    wiiflash_gx::m154::ON.store(!off("draws"), Relaxed);
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m154_sqrt_set(on: i32);
    fn wiiflash_m154_sqrt_stats(out: *mut u32);
}

/// Wii: square roots (host.c): on, self-test values and differences from the library.
fn sqrt_line() -> String {
    #[cfg(target_os = "rvl-ios")]
    {
        let mut o = [0u32; 3];
        unsafe { wiiflash_m154_sqrt_stats(o.as_mut_ptr()) };
        return format!("fast square roots {} (self-test {} values, {} differences) | ", o[2], o[0], o[1]);
    }
    #[cfg(not(target_os = "rvl-ios"))]
    String::new()
}

pub fn read_env() {
    apply(&|n| std::env::var_os(if n.is_empty() { "WIIFLASH_M154_OFF".to_string() } else { format!("WIIFLASH_M154_{}_OFF", n.to_uppercase()) }).is_some());
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| crate::devcfg::marker_in(dir, &if n.is_empty() { "m154-off.txt".to_string() } else { format!("m154-{n}-off.txt") }));
}

pub fn line() -> String {
    let b = |i: usize| wiiflash_gx::soft::m152::BIG_N[i].load(Relaxed);
    sqrt_line() + &format!("m154: triangle boxes of any size {} (meshes skipped whole {}, coarser boxes {}, no boxes {}, most boxes in a draw {}) | {} | {}",
        wiiflash_gx::soft::m152::BIG_ON.load(Relaxed) as u8, b(0), b(1), b(2), b(3), wiiflash_gx::soft::m152::m154::line(), wiiflash_gx::m154::line())
        + &wiiflash_gx::m154::last_lines(3).iter().map(|l| format!("\n    last loading, {l}")).collect::<String>()
}
