//! WiiFlash Mission 156: engine changes that are not tied to one file, their switches and counters.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// (G1) Calls without an activation also for arguments that the ordinary call converts without running any code: an
/// object of a subclass, null, an int for a Number, String and Object parameters. Before, one such argument sent every
/// call of that method the long way (Run 3's Vector.sort comparison: base class parameter, subclass objects).
/// m156-off.txt / WIIFLASH_M156_OFF on the PC.
pub static ARGS: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn args() -> bool {
    ARGS.load(Relaxed)
}

/// (D1) The `prototype` object of a function is made when something asks for it (function_object.rs).
pub static LAZY_PROTOS: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn lazy_protos() -> bool {
    LAZY_PROTOS.load(Relaxed)
}

/// (E1) New Vector.<Number>/<int>/<uint> objects keep plain f64/i32 elements (avm2/vector.rs). m156-vectors-off.txt.
pub static TYPED_VECTORS: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn typed_vectors() -> bool {
    TYPED_VECTORS.load(Relaxed)
}

/// Array/Vector sorts with an ActionScript comparison: [sorts, elements, comparisons, most comparisons in one sort].
pub static SORTS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
pub static SORT_US: AtomicU32 = AtomicU32::new(0);
pub fn sorted(elements: usize, comparisons: u32, us: u64) {
    SORTS[0].fetch_add(1, Relaxed);
    SORTS[1].fetch_add(elements as u32, Relaxed);
    SORTS[2].fetch_add(comparisons, Relaxed);
    SORTS[3].fetch_max(comparisons, Relaxed);
    SORT_US.fetch_add(us as u32, Relaxed);
}
/// Frozen vtable maps made so far: [maps, entries, bytes, compared with the hash table (PC check)].
pub static TRAITS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
pub fn line() -> String {
    let t: [u32; 4] = std::array::from_fn(|i| TRAITS[i].load(Relaxed));
    let s: [u32; 4] = std::array::from_fn(|i| SORTS[i].load(Relaxed));
    format!(
        "converted arguments {} | Vector sorts {} ({} elements, {} comparisons, most in one {}, {} ms in all) | vtable maps made {} ({} entries, {} KiB, checked {})",
        if args() { "on" } else { "off" },
        s[0], s[1], s[2], s[3],
        SORT_US.load(Relaxed) / 1000,
        t[0], t[1], t[2] / 1024, t[3]
    )
}
