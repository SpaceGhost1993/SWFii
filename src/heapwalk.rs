//! Mission 46: walk of newlib's malloc heap (dlmalloc 2.6, newlib's mallocr.c, as linked into the Wii build).
//!
//! Layout (newlib mallocr.c, verified against the devkitPPC libc.a disassembly: requests round as (n + 11) & ~7,
//! minimum chunk 16, `__malloc_av_` holds 129 bin pairs with `top` at index 2): chunks lie end to end in each sbrk
//! region; each chunk starts with a 4-byte prev_size word and a 4-byte size word whose bit 0 (PREV_INUSE) says
//! whether the PREVIOUS chunk is in use; the region's last chunk is `top`. When libogc's sbrk moves the heap from MEM1
//! to MEM2, newlib closes the MEM1 region with two 4-byte fenceposts (size 4 | PREV_INUSE) after its old top.
//!
//! The walk only reads, never allocates, checks every header (size >= 16, multiple of 8, inside the region) and
//! never reads past the region's end; on anything unexpected it stops with an error code. The same code runs on the
//! Wii (under newlib's malloc lock, see wii.rs) and in the PC unit tests below on synthetic heaps.

pub const CLASSES: usize = 24;

/// Result of a walk (repr(C): also filled for host.c). Sizes are chunk sizes in bytes, headers included.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WfWalk {
    /// 1 = walked to top; 2 bad chunk size, 3 ran past the region end, 4 MEM2 start not found, 5 no heap.
    pub ok: u32,
    pub regions: u32,
    pub used: u32,
    pub used_n: u32,
    pub free_b: u32,
    pub free_n: u32,
    pub top: u32,
    pub big_free: u32,
    /// Bytes walked in the first and second region.
    pub r1: u32,
    pub r2: u32,
    /// In-use bytes and chunks by class: class = bit length of (chunk size - 4), about the requested size.
    pub cls_b: [u32; CLASSES],
    pub cls_n: [u32; CLASSES],
    /// Largest in-use chunks, biggest first.
    pub largest: [u32; 6],
    /// The probed block: its chunk size; next chunk 1 top / 2 free / 3 in use, and its size; previous chunk's size if
    /// it is free (0 if in use).
    pub p_size: u32,
    pub p_next: u32,
    pub p_next_size: u32,
    pub p_prev_free: u32,
    /// Mission 56: free chunks (top excluded) by chunk size: < 256 B, < 4 KiB, < 64 KiB, < 1 MiB, >= 1 MiB: count, bytes.
    pub free_hn: [u32; 5],
    pub free_hb: [u32; 5],
    /// Mission 96: where the largest free chunk is, the size of the in-use chunk right after it (what keeps it from
    /// joining the free memory above), the four largest free chunks (top excluded), and top's address.
    pub big_at: u32,
    pub big_next: u32,
    pub free4: [u32; 4],
    pub top_at: u32,
    /// Mission 98: in-use chunks directly after a free chunk of >= 1 MiB (what splits large free memory): the first
    /// four by address, their chunk sizes, and how many there are.
    pub pins: [u32; 4],
    pub pin_sz: [u32; 4],
    pub pin_n: u32,
}

/// Mission 56: bucket of a free chunk size for `free_hn` / `free_hb`.
pub fn free_bucket(s: u32) -> usize {
    match s {
        0..256 => 0,
        256..4096 => 1,
        4096..65536 => 2,
        65536..1048576 => 3,
        _ => 4,
    }
}

impl WfWalk {
    pub const ZERO: WfWalk = WfWalk { ok: 0, regions: 0, used: 0, used_n: 0, free_b: 0, free_n: 0, top: 0, big_free: 0, r1: 0,
                                      r2: 0, cls_b: [0; CLASSES], cls_n: [0; CLASSES], largest: [0; 6], p_size: 0, p_next: 0,
                                      p_next_size: 0, p_prev_free: 0, free_hn: [0; 5], free_hb: [0; 5],
                                      big_at: 0, big_next: 0, free4: [0; 4], top_at: 0, pins: [0; 4], pin_sz: [0; 4],
                                      pin_n: 0 };
    pub fn status(&self) -> &'static str {
        match self.ok {
            1 => "ok",
            2 => "bad chunk size",
            3 => "ran past region end",
            4 => "MEM2 start not found",
            5 => "no heap",
            _ => "not run",
        }
    }
}

/// Size class of a requested size (bit length, capped), shared with the allocator's own per-class counts.
#[inline]
pub fn class(n: usize) -> usize {
    ((usize::BITS - n.leading_zeros()) as usize).min(CLASSES - 1)
}

/// What the walk needs to know about the heap (all addresses).
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// newlib's `top` (av_[2]).
    pub top: usize,
    /// newlib's `__malloc_sbrk_base` (the first address sbrk returned; usize::MAX if malloc never ran).
    pub sbrk_base: usize,
    /// True when top is in the second region (the heap moved to MEM2).
    pub second: bool,
    /// End of the first region when the heap has moved on (MEM1's arena low end: nothing sbrks MEM1 afterwards).
    pub end1: usize,
    /// Start of the second region (MEM2's arena low end when main() began; checked by reaching top exactly).
    pub start2: usize,
}

#[inline]
unsafe fn head(p: usize) -> u32 {
    unsafe { core::ptr::read_volatile((p + 4) as *const u32) }
}
#[inline]
unsafe fn size(p: usize) -> u32 {
    unsafe { head(p) & !3 }
}

/// Walks [p, limit) up to `top` or a fencepost; no read ends past `limit`. 1 at top, 0 at a fencepost, < 0 error.
///
/// # Safety
/// [p, limit) must be readable memory.
unsafe fn region(w: &mut WfWalk, mut p: usize, limit: usize, top: usize, probe: usize, walked: &mut u32) -> i32 {
    let start = p;
    let mut after_big_free = false; // Mission 98
    loop {
        if p == top {
            // top's own header must fit; its size runs to the region end.
            if p + 8 > limit {
                return -3;
            }
            *walked = (p - start) as u32 + unsafe { size(top) };
            return 1;
        }
        if p + 8 > limit {
            return -3;
        }
        let s = unsafe { size(p) } as usize;
        if s == 4 {
            *walked = (p - start + 8) as u32; // double fencepost closing the region
            return 0;
        }
        if s < 16 || s & 7 != 0 || p + s + 8 > limit {
            return -2;
        }
        let n = p + s;
        let inuse = unsafe { head(n) } & 1 != 0;
        if p == probe {
            w.p_size = s as u32;
            w.p_prev_free = if unsafe { head(p) } & 1 != 0 { 0 } else { unsafe { core::ptr::read_volatile(p as *const u32) } };
            if n == top {
                w.p_next = 1;
                w.p_next_size = unsafe { size(top) };
            } else {
                let ns = unsafe { size(n) } as usize;
                if ns >= 16 && n + ns + 8 <= limit {
                    w.p_next = if unsafe { head(n + ns) } & 1 != 0 { 3 } else { 2 };
                    w.p_next_size = ns as u32;
                }
            }
        }
        let s32 = s as u32;
        if inuse && after_big_free {
            let k = w.pin_n as usize;
            if k < 4 {
                w.pins[k] = p as u32;
                w.pin_sz[k] = s32;
            }
            w.pin_n += 1;
        }
        after_big_free = !inuse && s32 >= 1 << 20;
        if inuse {
            let c = class(s - 4);
            w.used += s32;
            w.used_n += 1;
            w.cls_b[c] += s32;
            w.cls_n[c] += 1;
            if let Some(i) = w.largest.iter().position(|&x| s32 > x) {
                w.largest.copy_within(i..5, i + 1);
                w.largest[i] = s32;
            }
        } else {
            w.free_b += s32;
            w.free_n += 1;
            if s32 > w.big_free {
                // Mission 96: a free chunk is always followed by an in-use chunk (newlib coalesces free neighbours
                // and top), so this is the block that keeps it from growing.
                w.big_at = p as u32;
                w.big_next = if n == top { 0 } else { unsafe { size(n) } };
            }
            if let Some(i) = w.free4.iter().position(|&x| s32 > x) {
                w.free4.copy_within(i..3, i + 1);
                w.free4[i] = s32;
            }
            w.big_free = w.big_free.max(s32);
            w.free_hn[free_bucket(s32)] += 1;
            w.free_hb[free_bucket(s32)] += s32;
        }
        p = n;
    }
}

/// Walks the whole heap. `probe` is a pointer malloc gave out (or 0); its chunk is described in `p_*`.
///
/// # Safety
/// `b` must describe the live newlib heap (or a synthetic one) whose memory is readable, and nothing may change it
/// during the walk (on the Wii: hold newlib's malloc lock).
pub unsafe fn walk(b: &Bounds, probe: usize) -> WfWalk {
    let mut w = WfWalk::ZERO;
    if b.sbrk_base == usize::MAX || b.top == 0 {
        w.ok = 5;
        return w;
    }
    let probe = if probe != 0 { probe - 8 } else { 0 };
    let top_end = b.top + unsafe { size(b.top) } as usize;
    let r1 = (b.sbrk_base + 7) & !7;
    let lim1 = if b.second { b.end1 } else { top_end };
    let mut walked = 0;
    let mut r = unsafe { region(&mut w, r1, lim1, b.top, probe, &mut walked) };
    w.r1 = walked;
    w.regions = 1;
    if r == 0 && b.second {
        w.regions = 2;
        let mut walked2 = 0;
        r = unsafe { region(&mut w, (b.start2 + 7) & !7, top_end, b.top, probe, &mut walked2) };
        w.r2 = walked2;
        if r == 0 {
            r = -4;
        }
    } else if r == 0 {
        r = -4; // a fencepost but top is not in a second region
    }
    w.top = unsafe { size(b.top) };
    w.top_at = b.top as u32;
    w.ok = if r == 1 { 1 } else { (-r) as u32 };
    w
}

/// Largest single malloc possible from a walk: the biggest free chunk, top itself, or what one sbrk can still give.
/// Mission 52: before M52 this added top and the sbrk room together (top + room). newlib's malloc_extend_top asks
/// sbrk for the WHOLE request (nb + top_pad + MINSIZE, rounded up to a 4 KiB page), not for the part top lacks, so
/// that sum was never available: the Wii FATAL screen of Stick Madness 2 showed "largest 1410" (top 807 + MEM2 603)
/// for a heap whose real limit was its 847 KiB free chunk. While the heap is in MEM1, a larger request gets a fresh
/// MEM2 block. Minus chunk overhead.
pub fn largest_from(w: &WfWalk, mem1_left: u32, mem2_left: u32) -> u32 {
    // sbrk(round_up(nb + MINSIZE, 4096)) must fit in the room: the chunk can be at most the room's whole pages - 16.
    let by_sbrk = |room: u32| (room & !4095).saturating_sub(16);
    let mut b = w.big_free.max(w.top);
    b = b.max(by_sbrk(if w.regions == 2 { mem2_left } else { mem1_left }));
    if w.regions == 1 {
        b = b.max(by_sbrk(mem2_left));
    }
    if b > 16 { (b - 16) & !7 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a synthetic dlmalloc region: chunks (size, in_use) laid end to end, then top. Returns (buffer, chunk
    /// addresses, top address). PREV_INUSE bits are set from each previous chunk's state.
    struct Heap {
        buf: Vec<u64>,
    }
    impl Heap {
        fn new(bytes: usize) -> Heap {
            Heap { buf: vec![0u64; bytes / 8 + 4] }
        }
        fn base(&self) -> usize {
            self.buf.as_ptr() as usize
        }
        fn put(&mut self, at: usize, word: u32) {
            let p = (self.base() + at) as *mut u32;
            unsafe { p.write(word) };
        }
        /// Lays out chunks from offset `off`; the last entry is top (size only). Returns chunk offsets.
        fn layout(&mut self, off: usize, chunks: &[(u32, bool)], top: u32) -> (Vec<usize>, usize) {
            let mut at = off;
            let mut prev_inuse = true;
            let mut offs = Vec::new();
            for &(s, used) in chunks {
                offs.push(at);
                self.put(at + 4, s | prev_inuse as u32);
                if !used {
                    self.put(at + s as usize, s); // prev_size of the next chunk
                }
                prev_inuse = used;
                at += s as usize;
            }
            self.put(at + 4, top | prev_inuse as u32);
            (offs, at)
        }
    }

    /// Mission 96: host.c's wf_walk typedef must have exactly this layout (85 u32: the C side allocates it).
    #[test]
    fn layout_matches_host_c() {
        assert_eq!(std::mem::size_of::<WfWalk>(), (10 + 2 * CLASSES + 6 + 4 + 10 + 2 + 4 + 1 + 9) * 4);
        assert_eq!(std::mem::size_of::<WfWalk>(), 376);
    }

    /// Mission 98: the in-use chunks right after free chunks >= 1 MiB are reported (the owner's 16 B chunk between
    /// a freed SWF body and top); small free chunks do not count.
    #[test]
    fn pins_after_large_free_chunks() {
        let mib = 1u32 << 20;
        let mut h = Heap::new(4 * mib as usize + 8192);
        let (offs, top) = h.layout(0, &[(64, true), (2 * mib, false), (16, true), (1024, false), (32, true), (mib, false), (24, true)], 4096);
        let b = Bounds { top: h.base() + top, sbrk_base: h.base(), second: false, end1: 0, start2: 0 };
        let w = unsafe { walk(&b, 0) };
        assert_eq!(w.ok, 1, "{w:?}");
        assert_eq!(w.pin_n, 2);
        assert_eq!((w.pins[0] as usize, w.pin_sz[0]), ((h.base() + offs[2]) as u32 as usize, 16));
        assert_eq!((w.pins[1] as usize, w.pin_sz[1]), ((h.base() + offs[6]) as u32 as usize, 24));
    }

    #[test]
    fn one_region_counts_everything() {
        let mut h = Heap::new(4096);
        let (offs, top) = h.layout(0, &[(16, true), (24, true), (1032, false), (64, true), (2048, true)], 512);
        let b = Bounds { top: h.base() + top, sbrk_base: h.base(), second: false, end1: 0, start2: 0 };
        let w = unsafe { walk(&b, h.base() + offs[2] + 8) };
        assert_eq!(w.ok, 1, "{w:?}");
        assert_eq!((w.used, w.used_n), (16 + 24 + 64 + 2048, 4));
        assert_eq!((w.free_b, w.free_n, w.big_free, w.top), (1032, 1, 1032, 512));
        assert_eq!(w.r1, 16 + 24 + 1032 + 64 + 2048 + 512);
        assert_eq!(w.largest[..4], [2048, 64, 24, 16]);
        // Mission 96: the largest free chunk, its in-use upper neighbour, the free-chunk list, top's address
        assert_eq!((w.big_at as usize, w.big_next), ((h.base() + offs[2]) as u32 as usize, 64));
        assert_eq!(w.free4, [1032, 0, 0, 0]);
        assert_eq!(w.top_at as usize, (h.base() + top) as u32 as usize);
        assert_eq!(w.cls_b[class(2044)], 2048);
        assert_eq!(w.cls_n[class(12)], 1);
        // probed block (the free one here): next is in use, previous in use
        assert_eq!((w.p_size, w.p_next, w.p_next_size, w.p_prev_free), (1032, 3, 64, 0));
        let w2 = unsafe { walk(&b, h.base() + offs[4] + 8) };
        assert_eq!((w2.p_size, w2.p_next, w2.p_next_size), (2048, 1, 512));
        let w3 = unsafe { walk(&b, h.base() + offs[3] + 8) };
        assert_eq!((w3.p_next, w3.p_prev_free), (3, 1032), "the chunk after the free one sees its size");
    }

    #[test]
    fn two_regions_with_fenceposts() {
        let mut h = Heap::new(8192);
        // region 1 at 0: two chunks, then the old top shrunk to 40 and freed, then two 4-byte fenceposts
        let (_, old_top) = h.layout(0, &[(32, true), (48, true)], 40);
        h.put(old_top + 4, 40 | 1); // old top: free chunk (prev in use)
        h.put(old_top + 40, 40); // its prev_size for the fencepost
        h.put(old_top + 40 + 4, 4); // fencepost 1 (size word at +44): PREV_INUSE cleared, the old top is free
        h.put(old_top + 48, 4 | 1); // fencepost 2: newlib puts it SIZE_SZ further, its size word at +48
        let end1 = old_top + 56; // the old top's original end (newlib shrank it by 12 and rounded down to 8)
        // region 2 at 4000 (an 8-aligned "MEM2" start): chunks then top
        let (_, top) = h.layout(4000, &[(256, true), (128, false), (16, true)], 1024);
        let b = Bounds { top: h.base() + top, sbrk_base: h.base(), second: true, end1: h.base() + end1, start2: h.base() + 4000 };
        let w = unsafe { walk(&b, 0) };
        assert_eq!(w.ok, 1, "{w:?}");
        assert_eq!(w.regions, 2);
        assert_eq!((w.used, w.used_n), (32 + 48 + 256 + 16, 4));
        assert_eq!((w.free_b, w.free_n), (40 + 128, 2));
        assert_eq!((w.free_hn, w.free_hb), ([2, 0, 0, 0, 0], [40 + 128, 0, 0, 0, 0]));
        assert_eq!([free_bucket(255), free_bucket(256), free_bucket(4096), free_bucket(65535), free_bucket(1 << 20)], [0, 1, 2, 2, 4]);
        assert_eq!((w.r1, w.r2), ((old_top + 48) as u32, 256 + 128 + 16 + 1024), "walked up to the fenceposts");
        assert!(w.r1 as usize <= end1);
        // One sbrk of whole pages, not top (1024) + room: 5000 B room -> a 4096 - 16 chunk; 20000 -> 16384 - 16.
        assert_eq!(largest_from(&w, 0, 5000), (4096 - 16 - 16) & !7);
        assert_eq!(largest_from(&w, 0, 20000), (16384 - 16 - 16) & !7);
        assert_eq!(largest_from(&w, 0, 500), (1024 - 16) & !7, "top alone when sbrk cannot give a page");
    }

    /// Mission 52: the Wii FATAL screen's numbers (KiB): biggest free 847, top 807, MEM2 room 603 -> 847, not 1410.
    #[test]
    fn largest_is_not_top_plus_room() {
        let mut w = WfWalk::ZERO;
        w.regions = 2;
        (w.big_free, w.top) = (867_500, 826_368);
        let l = largest_from(&w, 0, 617_472);
        assert_eq!(l, (867_500 - 16) & !7);
        assert!(l < 867_848, "an 867840-byte request (chunk 867848) does not fit, as on the Wii");
    }

    #[test]
    fn corrupt_headers_stop_without_reading_past_the_end() {
        let mut h = Heap::new(1024);
        let (offs, top) = h.layout(0, &[(16, true), (32, true)], 64);
        let b = Bounds { top: h.base() + top, sbrk_base: h.base(), second: false, end1: 0, start2: 0 };
        h.put(offs[1] + 4, 12 | 1); // size below the minimum
        assert_eq!(unsafe { walk(&b, 0) }.ok, 2);
        h.put(offs[1] + 4, 36 | 1); // not a multiple of 8
        assert_eq!(unsafe { walk(&b, 0) }.ok, 2);
        h.put(offs[1] + 4, 4096 | 1); // runs past the region
        assert_eq!(unsafe { walk(&b, 0) }.ok, 2);
        h.put(offs[1] + 4, 32 + 64 | 1); // skips over top exactly: must stop, not read beyond top's end
        assert_eq!(unsafe { walk(&b, 0) }.ok, 2);
        // a fencepost although top is in the same region
        h.put(offs[1] + 4, 4 | 1);
        assert_eq!(unsafe { walk(&b, 0) }.ok, 4);
        // MEM2 start wrong: the second region never reaches top
        let none = Bounds { sbrk_base: usize::MAX, ..b };
        assert_eq!(unsafe { walk(&none, 0) }.ok, 5);
    }

    #[test]
    fn classes_match_the_allocator() {
        for n in [1usize, 15, 16, 17, 1000, 81920, 1 << 22, 1 << 30] {
            assert_eq!(class(n), crate::m45::class(n));
        }
    }
}
