//! Mission 153 switches and export lines (memory below 64 KiB when newlib's heap is full or in pieces).
//! Runtime switches (empty files in SD:/wiiflash/; PC: environment variables):
//!   m153-off.txt            every M153 change that has a switch off (= beta 1.52's tiers); PC WIIFLASH_M153_OFF
//!   m153-share-off.txt      the region's gaps are lent up to a fixed 2 MiB only, by the M94/M96/M116 rules; WIIFLASH_M153_SHARE_OFF
//!   m153-poolpages-off.txt  small-object pool pages come from newlib only; WIIFLASH_M153_POOLPAGES_OFF
//!   m153-memo-off.txt       newlib is asked first for every request, however often it refused; WIIFLASH_M153_MEMO_OFF
//!   m153-scratch-off.txt    tessellation slots are ordinary allocations; WIIFLASH_M153_SCRATCH_OFF
//! Without a switch (corrections, not tuning): fallible sweep and output pieces, point runs.
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    crate::dmaregion::M153_SHARE.store(all && !off("share"), Relaxed);
    crate::dmaregion::M153_POOLPAGES.store(all && !off("poolpages"), Relaxed);
    crate::dmaregion::M153_MEMO.store(all && !off("memo"), Relaxed);
    ruffle_render::tessellator::wiiflash_m153_scratch::ON.store(all && !off("scratch"), Relaxed);
}

pub fn read_env() {
    apply(&|n| std::env::var_os(if n.is_empty() { "WIIFLASH_M153_OFF".to_string() } else { format!("WIIFLASH_M153_{}_OFF", n.to_uppercase()) }).is_some());
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| crate::devcfg::marker_in(dir, &if n.is_empty() { "m153-off.txt".to_string() } else { format!("m153-{n}-off.txt") }));
}

/// The tiers in one line. The figures overlap by design and are not to be added: "lent" is part of the region's live bytes.
pub fn line() -> String {
    use crate::dmaregion::{m153_live, m153n as n, M153_N};
    let (g, l) = (|i: usize| M153_N[i].load(Relaxed), m153_live());
    let s = |i: usize| ruffle_render::tessellator::wiiflash_m153_scratch::N[i].load(Relaxed);
    let st = crate::dmaregion::stats();
    format!(
        "m153: shared region {} | lent to requests < 64 KiB: {} KiB (peak {}, limit {}) = slabs {} (peak {}) of 64 KiB + pool pages {} (peak {}) of 16 KiB + own gaps | held {} (with plenty left {}), critical {}, refused {} | newlib skipped {} (notes {}) | resized in place {} | region free {} KiB in {} gaps, largest {} KiB | tessellation slots {} (from kept pages {}), pages now {} (peak {}), taken {} returned {}, page refused {}, slot refused {}",
        crate::dmaregion::M153_SHARE.load(Relaxed) as u8, l[0] >> 10, l[1] >> 10, crate::dmaregion::SHARE_MAX >> 10, l[4], l[5], l[2], l[3],
        g(n::HELD), g(n::HELD_CALM), g(n::CRITICAL), g(n::REFUSED), g(n::MEMO_HELD), g(n::MEMO_SET), g(n::INPLACE),
        st[3] / 1024, st[4], st[5] / 1024, s(0), s(1), s(6), s(7), s(2), s(3), s(4), s(5))
}
