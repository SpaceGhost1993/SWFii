//! WiiFlash Mission 155.2 (A/H): AVM2 lists that survive a broken-up heap.
//!
//! The owner's Run 3 crash (beta 1.55.1): `Vector.sort` copied its 1,391 values into ONE 22,256-byte block; the largest
//! free block was 15 KiB and the infallible request ended in the FATAL screen. Here:
//! - `SegVec`: a temporary copy for a sort. One block when it is granted (as before, same code path and speed), else
//!   blocks of at most `SEG_BYTES`, each requested fallibly. `qsort_seg` performs exactly the comparisons and swaps of
//!   `globals::array::qsort`, so a compare function sees the same calls in the same order.
//! - `try_grow`: the Mission 127 growth policy with smaller steps before giving up.
//! Refused even then: the caller raises Flash's catchable Error #1000 with the list unchanged. Nothing is dropped.
use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// m1552-off.txt / Developer Settings (WIIFLASH_M1552_OFF on the PC): one block or Error #1000, no small blocks.
pub static ON: AtomicBool = AtomicBool::new(true);
/// Largest block of a segmented temporary (fits a page of the DMA region and the pool's neighbours).
pub const SEG_BYTES: usize = 4096;

/// Temporaries kept in small blocks because one block was refused, and the largest of them (bytes).
pub static SEGMENTED: AtomicU32 = AtomicU32::new(0);
pub static SEGMENTED_MAX: AtomicU32 = AtomicU32::new(0);
/// List growth granted in a smaller step than the policy asked for.
pub static SMALLER_STEP: AtomicU32 = AtomicU32::new(0);
/// List growth granted after the renderer gave back reconstructible memory.
pub static AFTER_RECLAIM: AtomicU32 = AtomicU32::new(0);
/// Error #1000 raised for a list, and the largest request refused (bytes).
pub static ERRORS: AtomicU32 = AtomicU32::new(0);
pub static ERRORS_MAX: AtomicU32 = AtomicU32::new(0);

/// Stage3D uploads made from rows because the whole-image block was refused.
pub static TEX_ROWS: AtomicU32 = AtomicU32::new(0);

/// ByteArray.compress calls answered with stored blocks (no room for the compressor's tables).
pub static STORED: AtomicU32 = AtomicU32::new(0);
/// The blocks miniz_oxide 0.8 asks for infallibly, rounded up: window, two hash tables, output, state / inflate state.
pub const DEFLATE_BLOCKS: [usize; 6] = [34 << 10, 64 << 10, 64 << 10, 86 << 10, 90 << 10, 8 << 10];
pub const INFLATE_BLOCKS: [usize; 1] = [48 << 10];
/// All of `sizes` can be had at the same time now (taken together, then given back).
pub fn blocks_ok(sizes: &[usize]) -> bool {
    let mut held: [Vec<u8>; 6] = Default::default();
    sizes.iter().zip(held.iter_mut()).all(|(&n, v)| v.try_reserve_exact(n).is_ok())
}
/// `src` as stored deflate blocks (RFC 1951 3.2.4), with the zlib header and Adler-32 (RFC 1950) when `zlib`. `out` has
/// room for `src.len() + 5 * (src.len() / 65535 + 1) + 6` bytes.
pub fn stored(src: &[u8], zlib: bool, out: &mut Vec<u8>) {
    if zlib {
        out.extend_from_slice(&[0x78, 0x01]);
    }
    let mut left = src;
    loop {
        let (now, rest) = left.split_at(left.len().min(65535));
        let n = now.len() as u16;
        out.push(rest.is_empty() as u8);
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(!n).to_le_bytes());
        out.extend_from_slice(now);
        left = rest;
        if left.is_empty() {
            break;
        }
    }
    if zlib {
        let (mut a, mut b) = (1u32, 0u32);
        for c in src.chunks(5552) {
            for &x in c {
                a += x as u32;
                b += a;
            }
            a %= 65521;
            b %= 65521;
        }
        out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    }
}

/// Large methods whose optimizer buffers were refused: [Error #1000, only the clean-up pass left out].
pub static OPT_REFUSED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// Texts / embedded files for ByteArrays refused (Error #1000).
pub static BYTES_REFUSED: AtomicU32 = AtomicU32::new(0);
/// Room for these blocks at once, after one reclaim if needed; Err = Error #1000. Small requests are not checked.
pub fn room_for<'gc>(activation: &mut crate::avm2::Activation<'_, 'gc>, sizes: &[usize]) -> Result<(), crate::avm2::Error<'gc>> {
    let most = sizes.iter().copied().max().unwrap_or(0);
    if most < 4096 || blocks_ok(sizes) {
        return Ok(());
    }
    activation.context.renderer.wiiflash_reclaim(most.saturating_mul(2));
    if blocks_ok(sizes) {
        return Ok(());
    }
    BYTES_REFUSED.fetch_add(1, Relaxed);
    Err(crate::avm2::error::make_error_1000(activation))
}

/// Mission 156 (J1): `left + right`; no memory after one reclaim = Error #1000 (it was a FATAL).
pub fn concat<'gc>(activation: &mut crate::avm2::Activation<'_, 'gc>, left: crate::string::AvmString<'gc>, right: crate::string::AvmString<'gc>) -> Result<crate::string::AvmString<'gc>, crate::avm2::Error<'gc>> {
    use crate::string::AvmString;
    if let Some(s) = AvmString::wiiflash_try_concat(activation.gc(), left, right) {
        return Ok(s);
    }
    activation.context.renderer.wiiflash_reclaim((left.len() + right.len()) * 4);
    if let Some(s) = AvmString::wiiflash_try_concat(activation.gc(), left, right) {
        return Ok(s);
    }
    BYTES_REFUSED.fetch_add(1, Relaxed);
    Err(crate::avm2::error::make_error_1000(activation))
}

/// Room for the text made of `parts` with a separator of `sep` characters between them (two bytes per character).
pub fn room_for_text<'gc>(activation: &mut crate::avm2::Activation<'_, 'gc>, parts: &[crate::string::AvmString<'gc>], sep: usize) -> Result<(), crate::avm2::Error<'gc>> {
    let wide = parts.iter().any(|p| p.is_wide()) as usize + 1;
    let n = parts.iter().map(|p| p.len()).sum::<usize>() + parts.len() * sep;
    room_for(activation, &[n * wide])
}

/// Method groups of AVM2 vtables: [made, shared].
pub static VT_GROUPS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// Stage3D textures refused, then tried again after a release: [made, still refused].
pub static TEX_RETRY: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

fn clamp(n: usize) -> u32 {
    n.min(u32::MAX as usize) as u32
}

pub fn count_error(bytes: usize) {
    ERRORS.fetch_add(1, Relaxed);
    ERRORS_MAX.fetch_max(clamp(bytes), Relaxed);
}

pub fn line() -> String {
    format!(
        "AVM2 lists {}: sort copies in small blocks {} (largest {} B), growth in a smaller step {}, after a reclaim {}, Error #1000 {} (largest {} B), 3D uploads by rows {}, ByteArray.compress stored {}, method groups made {} shared {}, 3D textures made on a second try {} (still refused {}), large methods refused {} (clean-up pass left out {}), byte texts refused {}, collector work lists in parts {}",
        if ON.load(Relaxed) { "on" } else { "off" },
        SEGMENTED.load(Relaxed),
        SEGMENTED_MAX.load(Relaxed),
        SMALLER_STEP.load(Relaxed),
        AFTER_RECLAIM.load(Relaxed),
        ERRORS.load(Relaxed),
        ERRORS_MAX.load(Relaxed),
        TEX_ROWS.load(Relaxed),
        STORED.load(Relaxed),
        VT_GROUPS[0].load(Relaxed),
        VT_GROUPS[1].load(Relaxed),
        TEX_RETRY[0].load(Relaxed),
        TEX_RETRY[1].load(Relaxed),
        OPT_REFUSED[0].load(Relaxed),
        OPT_REFUSED[1].load(Relaxed),
        BYTES_REFUSED.load(Relaxed),
        gc_arena::WIIFLASH_QUEUE_PARTS.load(Relaxed),
    )
}

/// A temporary list: one block, or blocks of `per` elements each.
pub enum SegVec<T> {
    One(Vec<T>),
    Many { blocks: Vec<Vec<T>>, per: usize, len: usize },
}

impl<T: Copy> SegVec<T> {
    const PER: usize = {
        let s = std::mem::size_of::<T>();
        // a power of two, so an index splits with a shift
        let n = SEG_BYTES / if s == 0 { 1 } else { s };
        if n == 0 { 1 } else { 1 << (usize::BITS - 1 - n.leading_zeros()) }
    };

    /// Room for exactly `n` elements; Err(bytes) when even small blocks are refused.
    pub fn with_room(n: usize) -> Result<Self, usize> {
        let bytes = n.saturating_mul(std::mem::size_of::<T>());
        let mut one = Vec::new();
        if one.try_reserve_exact(n).is_ok() {
            return Ok(SegVec::One(one));
        }
        if !ON.load(Relaxed) || n <= Self::PER {
            return Err(bytes);
        }
        let mut blocks: Vec<Vec<T>> = Vec::new();
        let count = n.div_ceil(Self::PER);
        blocks.try_reserve_exact(count).map_err(|_| bytes)?;
        for i in 0..count {
            let mut b = Vec::new();
            b.try_reserve_exact((n - i * Self::PER).min(Self::PER)).map_err(|_| bytes)?;
            blocks.push(b);
        }
        SEGMENTED.fetch_add(1, Relaxed);
        SEGMENTED_MAX.fetch_max(clamp(bytes), Relaxed);
        Ok(SegVec::Many { blocks, per: Self::PER, len: 0 })
    }

    /// Appends within the room asked for in `with_room` (never allocates; more is a bug and panics).
    pub fn push(&mut self, v: T) {
        match self {
            SegVec::One(o) => {
                assert!(o.len() < o.capacity());
                o.push(v)
            }
            SegVec::Many { blocks, per, len } => {
                let b = &mut blocks[*len / *per];
                assert!(b.len() < b.capacity());
                b.push(v);
                *len += 1;
            }
        }
    }

    pub fn len(&self) -> usize {
        match self {
            SegVec::One(o) => o.len(),
            SegVec::Many { len, .. } => *len,
        }
    }

    #[inline]
    pub fn get(&self, i: usize) -> T {
        match self {
            SegVec::One(o) => o[i],
            SegVec::Many { blocks, per, .. } => blocks[i / *per][i % *per],
        }
    }

    #[inline]
    pub fn set(&mut self, i: usize, v: T) {
        match self {
            SegVec::One(o) => o[i] = v,
            SegVec::Many { blocks, per, .. } => blocks[i / *per][i % *per] = v,
        }
    }

    #[inline]
    fn swap(&mut self, a: usize, b: usize) {
        let (x, y) = (self.get(a), self.get(b));
        self.set(a, y);
        self.set(b, x);
    }

    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
}

/// Sorts either form with the avmplus quicksort. The one-block form runs the original slice code.
pub fn sort<T: Copy, E>(v: &mut SegVec<T>, cmp: &mut impl FnMut(&T, &T) -> Result<Ordering, E>) -> Result<(), E> {
    if let SegVec::One(o) = v {
        return crate::avm2::globals::array::qsort(o, cmp);
    }
    let n = v.len();
    qsort_seg(v, 0, n, cmp)
}

/// `globals::array::qsort` on elements lo..hi of a segmented list: same comparisons, same swaps, same order.
fn qsort_seg<T: Copy, E>(
    v: &mut SegVec<T>,
    lo: usize,
    hi: usize,
    cmp: &mut impl FnMut(&T, &T) -> Result<Ordering, E>,
) -> Result<(), E> {
    let n = hi - lo;
    if n < 2 {
        return Ok(());
    }
    if n <= 3 {
        if cmp(&v.get(lo), &v.get(lo + 1))?.is_gt() {
            v.swap(lo, lo + 1);
        }
        if n == 3 && cmp(&v.get(lo + 1), &v.get(lo + 2))?.is_gt() {
            v.swap(lo + 1, lo + 2);
            if cmp(&v.get(lo), &v.get(lo + 1))?.is_gt() {
                v.swap(lo, lo + 1);
            }
        }
        return Ok(());
    }
    v.swap(lo, lo + n / 2);
    let mut left = 0;
    let mut right = n;
    loop {
        loop {
            left += 1;
            if left >= n || cmp(&v.get(lo + left), &v.get(lo))?.is_gt() {
                break;
            }
        }
        loop {
            right -= 1;
            if right == 0 || cmp(&v.get(lo + right), &v.get(lo))?.is_lt() {
                break;
            }
        }
        if right < left {
            break;
        }
        v.swap(lo + left, lo + right);
    }
    v.swap(lo, lo + right);
    let (fst, snd) = ((lo, lo + right), (lo + left, hi));
    // the smaller part first (equal sizes: the upper part first), as in the slice version
    let (a, b) = if fst.1 - fst.0 >= snd.1 - snd.0 { (snd, fst) } else { (fst, snd) };
    qsort_seg(v, a.0, a.1, cmp)?;
    qsort_seg(v, b.0, b.1, cmp)
}

/// Room for `additional` more elements under the Mission 127 policy, in smaller steps when that is refused.
/// Err(bytes) = refused, nothing changed.
#[inline]
pub fn try_grow<T>(v: &mut Vec<T>, additional: usize) -> Result<(), usize> {
    if v.capacity() - v.len() >= additional {
        return Ok(());
    }
    try_grow_slow(v, additional)
}

#[inline(never)]
fn try_grow_slow<T>(v: &mut Vec<T>, additional: usize) -> Result<(), usize> {
    let need = v.len().saturating_add(additional);
    let cap = v.capacity();
    let target = crate::wiiflash_m127::target::<T>(cap, need);
    if v.try_reserve_exact(target - v.len()).is_ok() {
        crate::wiiflash_m127::note::<T>(cap, need, target);
        return Ok(());
    }
    // a sixteenth more than needed, then exactly what is needed
    for t in [need.saturating_add(need / 16), need] {
        if t < target && v.try_reserve_exact(t - v.len()).is_ok() {
            SMALLER_STEP.fetch_add(1, Relaxed);
            return Ok(());
        }
    }
    Err(need.saturating_mul(std::mem::size_of::<T>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn many<T: Copy>(src: &[T], per: usize) -> SegVec<T> {
        SegVec::Many { blocks: src.chunks(per).map(|c| c.to_vec()).collect(), per, len: src.len() }
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// Same result AND the same sequence of compared pairs, for good, inconsistent and failing compare functions.
    #[test]
    fn m1552_segmented_sort_equals_slice_sort() {
        let mut r = Rng(0x1552);
        for round in 0..3000u64 {
            let n = (r.next() % 90) as usize + if round % 100 == 0 { 1400 } else { 0 };
            let spread = [2, 7, 50, 100_000][(round % 4) as usize];
            let src: Vec<(usize, i64)> = (0..n).map(|i| (i, (r.next() % spread) as i64)).collect();
            let mode = round % 5;
            let fail_at = if mode == 4 { (r.next() % 200) as usize } else { usize::MAX };
            let run = |seg: bool| {
                let mut calls: Vec<(usize, usize)> = Vec::new();
                let mut cmp = |a: &(usize, i64), b: &(usize, i64)| {
                    calls.push((a.0, b.0));
                    if calls.len() > fail_at {
                        return Err(());
                    }
                    Ok(match mode {
                        2 => Ordering::Greater,                                    // never consistent
                        3 => ((a.1 * 31 + b.1 * 17) % 3 - 1).cmp(&0),              // arbitrary
                        _ => a.1.cmp(&b.1),
                    })
                };
                if seg {
                    let mut v = many(&src, 8);
                    let e = sort(&mut v, &mut cmp).is_err();
                    (v.iter().collect::<Vec<_>>(), e, calls)
                } else {
                    let mut v = src.clone();
                    let e = crate::avm2::globals::array::qsort(&mut v, &mut cmp).is_err();
                    (v, e, calls)
                }
            };
            assert_eq!(run(false), run(true), "round {round} n {n} mode {mode}");
        }
    }

    /// Stored blocks inflate to the source; the compressor without the input copy gives the same stream as before; the
    /// probe sizes cover every block the compressor and the decompressor ask for.
    #[test]
    fn m1552_zlib_streams() {
        use std::io::Read;
        for n in [0usize, 1, 5, 5552, 65535, 65536, 200_000] {
            let src: Vec<u8> = (0..n).map(|i| ((i * i) >> 7) as u8 ^ (i as u8 & 3)).collect();
            for zlib in [true, false] {
                let mut s = Vec::new();
                stored(&src, zlib, &mut s);
                assert!(s.len() <= n + 5 * (n / 65535 + 1) + 6);
                let (mut back, mut old, mut new) = (Vec::new(), Vec::new(), Vec::new());
                let best = flate2::Compression::best();
                if zlib {
                    flate2::read::ZlibDecoder::new(&s[..]).read_to_end(&mut back).unwrap();
                    flate2::read::ZlibEncoder::new(&src[..], best).read_to_end(&mut old).unwrap();
                    flate2::bufread::ZlibEncoder::new(&src[..], best).read_to_end(&mut new).unwrap();
                } else {
                    flate2::read::DeflateDecoder::new(&s[..]).read_to_end(&mut back).unwrap();
                    flate2::read::DeflateEncoder::new(&src[..], best).read_to_end(&mut old).unwrap();
                    flate2::bufread::DeflateEncoder::new(&src[..], best).read_to_end(&mut new).unwrap();
                }
                assert!(back == src, "stored {n} {zlib}");
                assert!(old == new, "same stream {n} {zlib}");
            }
        }
    }
    #[test]
    fn m1552_segvec_layout() {
        assert!(SegVec::<[u8; 16]>::PER * 16 <= SEG_BYTES);
        assert_eq!(SegVec::<[u8; 16]>::PER, 256);
        assert_eq!(SegVec::<[u8; 24]>::PER, 128);
        let v = many(&(0..1000u32).collect::<Vec<_>>(), 256);
        assert_eq!(v.len(), 1000);
        assert!(v.iter().eq(0..1000));
    }

    #[test]
    fn m1552_growth_keeps_the_policy() {
        let (mut a, mut b): (Vec<[u8; 16]>, Vec<[u8; 16]>) = (Vec::new(), Vec::new());
        for _ in 0..5000 {
            crate::wiiflash_m127::grow(&mut a, 1);
            try_grow(&mut b, 1).unwrap();
            assert_eq!(a.capacity(), b.capacity());
            a.push([0; 16]);
            b.push([0; 16]);
        }
        assert!(try_grow(&mut b, usize::MAX / 64).is_err());
        assert_eq!(b.len(), 5000);
    }
}
