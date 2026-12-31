//! Mission 57: the GX DMA region's bookkeeping (pure logic, no allocation, no platform calls).
//!
//! Why (tools/newlib_replay_m57.rs, VERIFIED ON PC with a port of the Wii's newlib malloc): GX cache textures and large
//! vertex buffers (32-byte aligned, tens of KiB to 1.3 MiB, mostly short-lived) do not fit the holes of newlib's heap,
//! so each one extends the heap's top; small long-lived Rust objects then settle above them, and their space can no
//! longer return to the top. Over SM2's death -> Loose -> replay cycles the heap's span grows ~3 MiB per cycle while
//! live memory stays flat, until MEM2 is used up and only a fragmented heap is left (the M54 crash).
//!
//! The region keeps 32-byte aligned blocks of at least `MIN` bytes out of newlib's heap: it grows DOWN from the top of
//! the MEM2 arena (lowering Arena2Hi, which newlib's sbrk respects) and shrinks back (raising Arena2Hi) as soon as its
//! lowest block is freed. Inside it, freed blocks are kept in an address-ordered table and merged with their
//! neighbours; a request takes the smallest free block that fits (highest address on ties) or grows the region.
//! Nothing is reserved in advance. The region never grows when someone else has moved Arena2Hi (libogc's network,
//! Bluetooth and USB code lower it at init), past `CAP`, or closer than `MARGIN` to newlib's break; the caller then
//! uses newlib as before.
//! Addresses are u32 (the Wii's), the arena is reached through the `Arena` trait.

pub const MIN: u32 = 32 << 10;
pub const ALIGN: u32 = 32;
/// Most address space the region may span (no memory is reserved: this only bounds growth).
pub const CAP: u32 = 24 << 20;
/// Space always left between newlib's break (Arena2Lo) and the region.
pub const MARGIN: u32 = 64 << 10;
/// Free-table capacity; the region stops taking new blocks while the table is this close to full.
/// (Mission 153: 1,024 instead of 512: a freed block that finds the table full is lost until the region empties.)
pub const NFREE: usize = 1024;
pub const NFREE_STOP: usize = 960;

pub trait Arena {
    /// Arena2Lo: newlib's break in MEM2.
    fn lo(&self) -> u32;
    /// Arena2Hi.
    fn hi(&self) -> u32;
    fn set_hi(&mut self, v: u32);
}

/// Why a request was left to newlib.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// Arena2Hi is not the region's low end (someone else moved it).
    ArenaMoved = 0,
    /// Growing would come closer than MARGIN to newlib's break.
    NoRoom = 1,
    /// Growing would exceed CAP.
    Cap = 2,
    /// The free table is (nearly) full.
    Table = 3,
}

/// Mission 94: why the small overflow tier refused a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmallRefusal {
    /// no free gap is large enough (the tier never grows the region)
    NoGap = 0,
    /// the free table is close to full (entries kept for graphics blocks)
    Table = 1,
    /// the block would cut the only large gap below the size kept for graphics
    LastLargeGap = 2,
}

pub struct Region {
    /// Low end (lowest byte the region owns) and high end (exclusive). Both 0 before first use.
    pub lo: u32,
    pub hi: u32,
    free: [(u32, u32); NFREE],
    nfree: usize,
    pub live: u32,
    pub blocks: u32,
    pub peak_span: u32,
    pub allocs: u64,
    pub frees: u64,
    pub fallbacks: [u64; 4],
    /// Bytes handed back to the arena (Arena2Hi raised).
    pub returned: u64,
    /// Bytes that could not be recorded as free (table full): stay unusable until the region's end passes them.
    pub lost: u64,
    /// Mission 58: when true, a region whose low end someone else moved Arena2Hi below (libogc's NetCreateHeap when
    /// the diagnostic bridge starts the network: one 64 KiB heap, interrupts off, only downward) treats the gap as
    /// foreign memory (never handed out, never freed, never returned) and keeps growing below it. False = M57
    /// behaviour (decline with ArenaMoved until the region is empty).
    pub adopt: bool,
    /// Mission 58: bytes inside the span that belong to someone else, and how many moves were adopted.
    pub foreign: u64,
    pub adopted: u64,
}

impl Region {
    pub const fn new() -> Region {
        Region { lo: 0, hi: 0, free: [(0, 0); NFREE], nfree: 0, live: 0, blocks: 0, peak_span: 0, allocs: 0, frees: 0,
                 fallbacks: [0; 4], returned: 0, lost: 0, adopt: true, foreign: 0, adopted: 0 }
    }
    pub fn span(&self) -> u32 {
        self.hi - self.lo
    }
    pub fn free_count(&self) -> usize {
        self.nfree
    }
    pub fn free_bytes(&self) -> u64 {
        self.free[..self.nfree].iter().map(|&(_, z)| z as u64).sum()
    }
    /// Mission 138 (A, window eviction): copy the address-ordered free table into `out`; returns the entries copied.
    pub fn free_spans(&self, out: &mut [(u32, u32)]) -> usize {
        let n = self.nfree.min(out.len());
        out[..n].copy_from_slice(&self.free[..n]);
        n
    }
    pub fn largest_free(&self) -> u32 {
        self.free[..self.nfree].iter().map(|&(_, z)| z).max().unwrap_or(0)
    }
    /// True for an address inside the region (newlib's blocks always lie below Arena2Lo <= lo).
    pub fn owns(&self, a: u32) -> bool {
        self.hi != 0 && a >= self.lo && a < self.hi
    }
    fn remove_at(&mut self, i: usize) {
        self.free.copy_within(i + 1..self.nfree, i);
        self.nfree -= 1;
    }
    fn insert_at(&mut self, i: usize, e: (u32, u32)) -> bool {
        if self.nfree == NFREE {
            return false;
        }
        self.free.copy_within(i..self.nfree, i + 1);
        self.free[i] = e;
        self.nfree += 1;
        true
    }

    /// A block of `size` bytes (rounded up to 32), 32-byte aligned, or why not.
    pub fn alloc(&mut self, size: u32, a: &mut dyn Arena) -> Result<u32, Fallback> {
        let s = size.checked_add(ALIGN - 1).map(|v| v & !(ALIGN - 1)).ok_or(Fallback::Cap)?;
        if self.nfree >= NFREE_STOP {
            self.fallbacks[Fallback::Table as usize] += 1;
            return Err(Fallback::Table);
        }
        // best fit: smallest block that fits, highest address on ties
        let mut best: Option<usize> = None;
        for i in 0..self.nfree {
            let (fa, fz) = self.free[i];
            if fz >= s {
                match best {
                    Some(b) if self.free[b].1 < fz || (self.free[b].1 == fz && self.free[b].0 > fa) => {}
                    _ => best = Some(i),
                }
            }
        }
        if let Some(i) = best {
            let (fa, fz) = self.free[i];
            if fz == s {
                self.remove_at(i);
            } else {
                self.free[i] = (fa + s, fz - s);
            }
            self.took(s);
            return Ok(fa);
        }
        // grow down (first use: start at the arena's current top, rounded down to 32)
        if self.hi == 0 {
            let top = a.hi() & !(ALIGN - 1);
            if top < a.lo() {
                self.fallbacks[Fallback::NoRoom as usize] += 1;
                return Err(Fallback::NoRoom);
            }
            if top != a.hi() {
                a.set_hi(top);
            }
            self.hi = top;
            self.lo = top;
        }
        if a.hi() != self.lo {
            // Mission 58: adopt a downward move (the gap [new Arena2Hi, lo) is someone else's); anything else declines.
            let h = a.hi();
            let ah = h & !(ALIGN - 1);
            if !(self.adopt && h < self.lo && ah >= a.lo()) {
                self.fallbacks[Fallback::ArenaMoved as usize] += 1;
                return Err(Fallback::ArenaMoved);
            }
            if ah != h {
                a.set_hi(ah);
            }
            self.foreign += (self.lo - ah) as u64;
            self.adopted += 1;
            self.lo = ah;
        }
        // a free block at the low end is joined to the growth
        let have = if self.nfree > 0 && self.free[0].0 == self.lo { self.free[0].1 } else { 0 };
        let need = s - have;
        let newlo = match self.lo.checked_sub(need) {
            Some(v) => v,
            None => {
                self.fallbacks[Fallback::NoRoom as usize] += 1;
                return Err(Fallback::NoRoom);
            }
        };
        if newlo < a.lo().saturating_add(MARGIN) {
            self.fallbacks[Fallback::NoRoom as usize] += 1;
            return Err(Fallback::NoRoom);
        }
        if self.hi - newlo > CAP {
            self.fallbacks[Fallback::Cap as usize] += 1;
            return Err(Fallback::Cap);
        }
        if have > 0 {
            self.remove_at(0);
        }
        a.set_hi(newlo);
        self.lo = newlo;
        self.peak_span = self.peak_span.max(self.hi - self.lo);
        self.took(s);
        Ok(newlo)
    }
    /// Mission 94: a block of `size` bytes (rounded up to 32) for the small overflow tier, taken ONLY from an existing
    /// free gap (best fit, as `alloc`; the region never grows for it). Refused (reason code, see `SmallRefusal`) while
    /// the free table holds `table_stop` entries or more (the rest stay for graphics blocks), and when the block would
    /// cut the region's only gap of at least `keep_largest` bytes below that size (large graphics blocks need it).
    pub fn alloc_in_gap(&mut self, size: u32, keep_largest: u32, table_stop: usize) -> Result<u32, SmallRefusal> {
        let s = size.checked_add(ALIGN - 1).map(|v| v & !(ALIGN - 1)).ok_or(SmallRefusal::NoGap)?;
        if self.nfree >= table_stop {
            return Err(SmallRefusal::Table);
        }
        let mut best: Option<usize> = None;
        for i in 0..self.nfree {
            let (fa, fz) = self.free[i];
            if fz >= s {
                match best {
                    Some(b) if self.free[b].1 < fz || (self.free[b].1 == fz && self.free[b].0 > fa) => {}
                    _ => best = Some(i),
                }
            }
        }
        let Some(i) = best else { return Err(SmallRefusal::NoGap) };
        let (fa, fz) = self.free[i];
        if fz >= keep_largest && fz - s < keep_largest {
            let big = self.free[..self.nfree].iter().filter(|&&(_, z)| z >= keep_largest).count();
            if big <= 1 {
                return Err(SmallRefusal::LastLargeGap);
            }
        }
        if fz == s {
            self.remove_at(i);
        } else {
            self.free[i] = (fa + s, fz - s);
        }
        self.took(s);
        Ok(fa)
    }
    /// Mission 153 (B2): one more lent block can never make the free table overflow. Two gaps always have a live block (or a
    /// piece adopted from someone else) between them, so there are at most blocks + adopted + 1 gaps; `spare` entries stay for
    /// graphics blocks.
    pub fn may_lend(&self, spare: usize) -> bool {
        self.blocks as usize + self.adopted as usize + 2 + spare <= NFREE
    }
    fn took(&mut self, s: u32) {
        self.live += s;
        self.blocks += 1;
        self.allocs += 1;
    }

    /// Free a block this region returned for `size` bytes.
    pub fn free(&mut self, addr: u32, size: u32, a: &mut dyn Arena) {
        let s = (size + ALIGN - 1) & !(ALIGN - 1);
        debug_assert!(self.owns(addr) && addr + s <= self.hi);
        self.live -= s;
        self.blocks -= 1;
        self.frees += 1;
        let (mut fa, mut fz) = (addr, s);
        // position: first free block above addr
        let mut i = self.free[..self.nfree].partition_point(|&(x, _)| x < addr);
        if i > 0 && self.free[i - 1].0 + self.free[i - 1].1 == fa {
            fa = self.free[i - 1].0;
            fz += self.free[i - 1].1;
            self.remove_at(i - 1);
            i -= 1;
        }
        if i < self.nfree && self.free[i].0 == fa + fz {
            fz += self.free[i].1;
            self.remove_at(i);
        }
        if fa == self.lo && a.hi() == self.lo {
            // the lowest block: give it back to the arena
            self.lo += fz;
            a.set_hi(self.lo);
            self.returned += fz as u64;
            if self.lo == self.hi {
                // empty: the next use starts again at the arena's top
                self.lo = 0;
                self.hi = 0;
            }
            return;
        }
        if !self.insert_at(i, (fa, fz)) {
            self.lost += fz as u64;
        }
    }
}

impl Default for Region {
    fn default() -> Self {
        Region::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct A {
        lo: u32,
        hi: u32,
    }
    impl Arena for A {
        fn lo(&self) -> u32 { self.lo }
        fn hi(&self) -> u32 { self.hi }
        fn set_hi(&mut self, v: u32) { self.hi = v }
    }
    #[test]
    fn m94_alloc_in_gap_uses_gaps_only_best_fit() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9100_0000 };
        let mut r = Region::new();
        // empty region: no gap, and the region does not grow for the small tier
        assert_eq!(r.alloc_in_gap(40_000, 512 << 10, 384), Err(SmallRefusal::NoGap));
        assert_eq!((r.span(), a.hi), (0, 0x9100_0000));
        // blocks: x (top) 128K, y 64K, z 256K, w 64K (lowest); free x and z: gaps of 128K and 256K
        let x = r.alloc(128 << 10, &mut a).unwrap();
        let _y = r.alloc(64 << 10, &mut a).unwrap();
        let z = r.alloc(256 << 10, &mut a).unwrap();
        let _w = r.alloc(64 << 10, &mut a).unwrap();
        r.free(x, 128 << 10, &mut a);
        r.free(z, 256 << 10, &mut a);
        let (span, hi, live) = (r.span(), a.hi, r.live);
        // 43,380 B (the M93 SM63 failure) goes into the smaller fitting gap (best fit), rounded to 32
        let p = r.alloc_in_gap(43_380, 512 << 10, 384).unwrap();
        assert_eq!(p, x);
        assert_eq!(r.live, live + ((43_380 + 31) & !31));
        assert_eq!((r.span(), a.hi), (span, hi));
        // exact fit removes the gap: 256K block into z's gap
        assert_eq!(r.alloc_in_gap(256 << 10, 512 << 10, 384), Ok(z));
        assert_eq!(r.alloc_in_gap(100 << 10, 512 << 10, 384), Err(SmallRefusal::NoGap));
        // freeing a tier block merges as any block
        r.free(p, 43_380, &mut a);
        assert_eq!(r.largest_free(), 128 << 10);
    }

    #[test]
    fn m94_alloc_in_gap_keeps_the_last_large_gap_and_free_table_room() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9200_0000 };
        let mut r = Region::new();
        let big = r.alloc(540 << 10, &mut a).unwrap();
        let _g = r.alloc(32 << 10, &mut a).unwrap();
        r.free(big, 540 << 10, &mut a);
        // the only gap >= 512K would drop below 512K: refused; a block that leaves >= 512K is fine
        assert_eq!(r.alloc_in_gap(40 << 10, 512 << 10, 384), Err(SmallRefusal::LastLargeGap));
        assert!(r.alloc_in_gap(20 << 10, 512 << 10, 384).is_ok());
        // with a second large gap the first may be cut
        let big2 = r.alloc(600 << 10, &mut a).unwrap();
        let _g2 = r.alloc(32 << 10, &mut a).unwrap();
        r.free(big2, 600 << 10, &mut a);
        assert!(r.alloc_in_gap(40 << 10, 512 << 10, 384).is_ok());
        // free table at the stop: refused before looking
        let mut r2 = Region::new();
        let mut a2 = A { lo: 0x8000_0000, hi: 0x9000_0000 };
        let blocks: Vec<u32> = (0..12).map(|_| r2.alloc(32 << 10, &mut a2).unwrap()).collect();
        for b in blocks.iter().step_by(2).take(5) {
            r2.free(*b, 32 << 10, &mut a2);
        }
        assert_eq!(r2.free_count(), 5);
        assert_eq!(r2.alloc_in_gap(16 << 10, 512 << 10, 5), Err(SmallRefusal::Table));
        assert!(r2.alloc_in_gap(16 << 10, 512 << 10, 6).is_ok());
    }

    #[test]
    fn grows_down_reuses_and_returns() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9100_0000 };
        let mut r = Region::new();
        let x = r.alloc(64 << 10, &mut a).unwrap();
        assert_eq!(x, 0x9100_0000 - (64 << 10));
        assert_eq!(a.hi, x);
        let y = r.alloc(100_000, &mut a).unwrap();
        assert_eq!(y % 32, 0);
        assert!(y < x);
        r.free(x, 64 << 10, &mut a); // upper block: kept as free
        assert_eq!(r.free_count(), 1);
        let z = r.alloc(40 << 10, &mut a).unwrap(); // fits in the freed block
        assert_eq!(z, x);
        r.free(y, 100_000, &mut a); // lowest: returned
        assert_eq!(a.hi, z);
        r.free(z, 40 << 10, &mut a); // merges with the rest of x's block, region empty
        assert_eq!(a.hi, 0x9100_0000);
        assert_eq!((r.lo, r.hi, r.live, r.blocks, r.free_count()), (0, 0, 0, 0, 0));
    }
    #[test]
    fn respects_arena_moved_margin_and_cap() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9000_0000 + (1 << 20) };
        let mut r = Region::new();
        r.adopt = false; // M57 semantics (adoption is tested in adopts_a_downward_arena_move)
        let x = r.alloc(512 << 10, &mut a).unwrap();
        assert_eq!(r.alloc(512 << 10, &mut a), Err(Fallback::NoRoom)); // would leave < MARGIN
        a.hi -= 4096; // someone else lowered Arena2Hi
        assert_eq!(r.alloc(64 << 10, &mut a), Err(Fallback::ArenaMoved));
        r.free(x, 512 << 10, &mut a); // cannot give back (arena moved): kept as free
        assert_eq!(a.hi, 0x9000_0000 + (1 << 20) - (512 << 10) - 4096);
        assert_eq!(r.free_count(), 1);
        let mut a = A { lo: 0x9000_0000, hi: 0x9400_0000 };
        let mut r = Region::new();
        let _ = r.alloc(CAP - (1 << 20), &mut a).unwrap();
        assert_eq!(r.alloc(2 << 20, &mut a), Err(Fallback::Cap));
    }
    #[test]
    fn adopts_a_downward_arena_move() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9100_0000 };
        let mut r = Region::new();
        let x = r.alloc(64 << 10, &mut a).unwrap();
        // the network heap takes 64 KiB below the region (Arena2Hi lowered, 32-aligned)
        let net_lo = (a.hi - (64 << 10) - 31) & !31;
        a.hi = net_lo;
        let y = r.alloc(100_000, &mut a).unwrap();
        assert!(y + ((100_000 + 31) & !31) <= net_lo, "must not overlap the foreign heap");
        assert_eq!(a.hi, y);
        assert_eq!(r.foreign, (x - net_lo) as u64);
        assert_eq!(r.adopted, 1);
        r.free(x, 64 << 10, &mut a); // above the foreign gap: kept as free
        assert_eq!(r.free_count(), 1);
        r.free(y, 100_000, &mut a); // lowest: returned up to the foreign gap only
        assert_eq!(a.hi, net_lo);
        assert_eq!(r.live, 0);
        assert_eq!(r.live as u64 + r.free_bytes() + r.lost + r.foreign, r.span() as u64);
        // M57 behaviour when adopt is off
        let mut a = A { lo: 0x9000_0000, hi: 0x9100_0000 };
        let mut r = Region::new();
        r.adopt = false;
        r.alloc(64 << 10, &mut a).unwrap();
        a.hi -= 64 << 10;
        assert_eq!(r.alloc(64 << 10, &mut a), Err(Fallback::ArenaMoved));
        // an upward move is never adopted
        let mut a = A { lo: 0x9000_0000, hi: 0x9100_0000 };
        let mut r = Region::new();
        r.alloc(64 << 10, &mut a).unwrap();
        a.hi += 4096;
        assert_eq!(r.alloc(64 << 10, &mut a), Err(Fallback::ArenaMoved));
    }
    #[test]
    fn random_with_foreign_moves_never_overlaps() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9300_0000 };
        let mut r = Region::new();
        let mut seed = 7u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut live: Vec<(u32, u32)> = Vec::new();
        let mut foreign: Vec<(u32, u32)> = Vec::new();
        for step in 0..100_000 {
            if step % 20_000 == 10_000 && r.span() > 0 {
                // someone else takes 64 KiB (+ odd bytes) below Arena2Hi
                let lo = (a.hi - (64 << 10) - 7) & !31;
                foreign.push((lo, a.hi - lo));
                a.hi = lo;
            }
            if rnd() % 100 < 52 || live.is_empty() {
                let s = (32 << 10) + rnd() % (1 << 20);
                if let Ok(p) = r.alloc(s, &mut a) {
                    assert_eq!(p % 32, 0);
                    assert!(p >= a.hi);
                    let e = p + ((s + 31) & !31);
                    for &(f, z) in &foreign {
                        assert!(e <= f || p >= f + z, "region block overlaps foreign memory");
                    }
                    live.push((p, s));
                }
            } else {
                let k = rnd() as usize % live.len();
                let (p, s) = live.swap_remove(k);
                r.free(p, s, &mut a);
            }
            assert_eq!(r.live as u64 + r.free_bytes() + r.lost + r.foreign, r.span() as u64);
        }
    }
    #[test]
    fn random_never_overlaps_and_merges_fully() {
        let mut a = A { lo: 0x9000_0000, hi: 0x9300_0000 };
        let mut r = Region::new();
        let mut seed = 99u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut live: Vec<(u32, u32)> = Vec::new();
        for _ in 0..200_000 {
            if rnd() % 100 < 52 || live.is_empty() {
                let s = (32 << 10) + rnd() % (1 << 20);
                if let Ok(p) = r.alloc(s, &mut a) {
                    assert_eq!(p % 32, 0);
                    assert!(p >= a.hi && p + s <= 0x9300_0000);
                    live.push((p, s));
                }
            } else {
                let k = rnd() as usize % live.len();
                let (p, s) = live.swap_remove(k);
                r.free(p, s, &mut a);
            }
            let mut v = live.clone();
            v.sort();
            for w in v.windows(2) {
                assert!(w[0].0 + ((w[0].1 + 31) & !31) <= w[1].0, "overlap");
            }
            for i in 1..r.nfree {
                assert!(r.free[i - 1].0 + r.free[i - 1].1 < r.free[i].0, "free table not merged/ordered");
            }
            assert_eq!(r.live as u64 + r.free_bytes() + r.lost, r.span() as u64);
        }
        for (p, s) in live.drain(..) {
            r.free(p, s, &mut a);
        }
        assert_eq!(a.hi, 0x9300_0000);
        assert_eq!(r.span(), 0);
    }
}
