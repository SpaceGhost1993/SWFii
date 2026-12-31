//! Mission 156 (E, "rtpack"): Stage3D render targets nobody draws or samples for a while are kept packed, without loss,
//! and never-filled textures are sampled from one shared zero tile. Run 3 keeps up to six 1 MiB targets and uses two.
//!
//! Coding: for every 32-byte line one mask byte (bit set = this 32-bit word equals the word before it) and the words that
//! differ, in pieces of 8 KiB (no large block is needed while memory is short).
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
/// presents without use after which a target is packed (PC tests: WIIFLASH_M156_RTPACK_IDLE)
pub static IDLE: AtomicU32 = AtomicU32::new(240);
/// presents so far (counts on over games; only differences are used)
pub static NOW: AtomicU32 = AtomicU32::new(0);
/// packed, restored, blocks handed to another texture, restores refused, not worth packing, KiB freed (sum), us, zero-tile draws
pub static STATS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
pub fn count(i: usize, n: u32) {
    STATS[i].fetch_add(n, Relaxed);
}
pub fn line() -> String {
    let s = |i: usize| STATS[i].load(Relaxed);
    format!(
        "idle render targets ({}): packed {}, restored {}, blocks handed on {}, restores refused {}, not worth packing {}, {} KiB freed in all, {} us | draws from the zero tile {}",
        if ON.load(Relaxed) { "on" } else { "off" }, s(0), s(1), s(2), s(3), s(4), s(5), s(6), s(7)
    )
}

#[repr(align(32))]
pub struct Zero([u8; 64]);
/// a 4 x 4 GX RGBA8 texture of transparent black
pub static ZERO: Zero = Zero([0; 64]);
impl Zero {
    pub fn as_ptr(&self) -> *const u8 {
        self.0.as_ptr()
    }
}

const PIECE: usize = 8 << 10;
pub struct Packed {
    pieces: Vec<Vec<u8>>,
    /// bytes of the unpacked tiles (a multiple of 32)
    len: usize,
}
#[derive(Debug, PartialEq)]
pub enum No {
    Memory,
    /// more than half of the original
    Large,
}
impl Packed {
    pub fn new(src: &[u8]) -> Result<Self, No> {
        if src.len() % 32 != 0 {
            return Err(No::Large);
        }
        let max = src.len() / 2 / PIECE;
        let mut pieces: Vec<Vec<u8>> = Vec::new();
        pieces.try_reserve_exact(max + 1).map_err(|_| No::Memory)?;
        let mut cur: Vec<u8> = Vec::new();
        let mut prev = 0u32;
        for l in src.chunks_exact(32) {
            if cur.capacity() - cur.len() < 33 {
                if cur.capacity() != 0 {
                    pieces.push(std::mem::take(&mut cur));
                }
                if pieces.len() >= max {
                    return Err(No::Large);
                }
                cur.try_reserve_exact(PIECE).map_err(|_| No::Memory)?;
            }
            let at = cur.len();
            cur.push(0);
            let mut mask = 0u8;
            for (i, w) in l.chunks_exact(4).enumerate() {
                let v = u32::from_ne_bytes([w[0], w[1], w[2], w[3]]);
                if v == prev {
                    mask |= 1 << i;
                } else {
                    cur.extend_from_slice(w);
                    prev = v;
                }
            }
            cur[at] = mask;
        }
        pieces.push(cur);
        Ok(Self { pieces, len: src.len() })
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn size(&self) -> usize {
        self.pieces.iter().map(|p| p.capacity()).sum()
    }
    /// The 32-byte lines in order.
    pub fn lines(&self, mut f: impl FnMut(usize, &[u8; 32])) {
        let (mut n, mut prev, mut o) = (0, [0u8; 4], [0u8; 32]);
        for p in &self.pieces {
            let mut i = 0;
            while i < p.len() {
                let mask = p[i];
                i += 1;
                for k in 0..8 {
                    if mask & 1 << k == 0 {
                        prev.copy_from_slice(&p[i..i + 4]);
                        i += 4;
                    }
                    o[k * 4..k * 4 + 4].copy_from_slice(&prev);
                }
                f(n, &o);
                n += 1;
            }
        }
    }
    pub fn unpack(&self, d: &mut [u8]) {
        self.lines(|n, l| d[n * 32..n * 32 + 32].copy_from_slice(l));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m156_rtpack_is_lossless_and_gives_up_on_noise() {
        // stars: few colours, long runs, across several pieces
        let mut a = vec![0u8; 256 << 10];
        let mut r = 1u32;
        for i in 0..6000 {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = a.len();
            a[r as usize % n] = i as u8;
        }
        let p = Packed::new(&a).unwrap();
        assert!(p.pieces.len() > 3 && p.size() < a.len() / 2);
        let mut b = vec![0xeeu8; a.len()];
        p.unpack(&mut b);
        assert_eq!(a, b);
        for x in a.iter_mut() {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            *x = (r >> 24) as u8;
        }
        assert_eq!(Packed::new(&a).err(), Some(No::Large));
    }
}
