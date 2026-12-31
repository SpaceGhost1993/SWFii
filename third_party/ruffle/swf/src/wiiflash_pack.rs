//! WiiFlash Mission 156 (E1): embedded data (DefineBinaryData) kept compressed in memory until the program asks for it.
//!
//! A SWF's body stays in memory for the whole session. Its embedded files are mostly text (level lists, sprite sheet
//! tables, fonts in source form) which the program reads once, if at all. After loading, the frontend may replace the
//! payload of large ones by a deflated copy; `BinaryData` gives the original bytes back when a ByteArray is made from
//! it, and LoaderInfo.bytes gives the original tag back. Nothing is written to any storage.
//!
//! Packed payload: id (u16) | MAGIC (the tag's reserved field) | original length of the data (u32) | raw deflate stream.
//! The reserved field is 0 in the format and never shown to a program. A tag that really carries MAGIC there gets 0
//! instead during the pass, so that a packed payload is never confused with an original one.
use crate::wiiflash_seg::{BuildError, Segments};
use miniz_oxide::deflate::core::{compress, create_comp_flags_from_zip_params, CompressorOxide, TDEFLFlush, TDEFLStatus};
use miniz_oxide::inflate::core::{decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF, DecompressorOxide};
use miniz_oxide::inflate::TINFLStatus;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
pub const MAGIC: u32 = 0x5746_5A31;
/// DefineBinaryData
pub const CODE: u16 = 87;
/// Smallest data worth it.
pub const MIN: usize = 4 << 10;
/// Most input bytes compressed per movie (bounds the time added to loading).
pub const MAX_WORK: usize = 4 << 20;
/// What the compressor's own tables need, asked for beforehand (its constructor cannot report a refusal).
const STATE_ROOM: usize = 512 << 10;
const SAMPLE: usize = 16 << 10;
const LEVEL: i32 = 4;
/// [tags packed, KiB before, KiB after, given back whole, given back failed]
pub static STATS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];

fn deflate(data: &[u8], room: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(room).ok()?;
    {
        let mut probe: Vec<u8> = Vec::new();
        probe.try_reserve_exact(STATE_ROOM).ok()?;
    }
    out.resize(room, 0);
    let mut d = Box::new(CompressorOxide::new(create_comp_flags_from_zip_params(LEVEL, 0, 0)));
    let (st, used, n) = compress(&mut d, data, &mut out[10..], TDEFLFlush::Finish);
    if st != TDEFLStatus::Done || used != data.len() {
        return None; // did not fit: not worth it
    }
    out.truncate(10 + n);
    Some(out)
}

/// The packed payload of the tag payload `pay` (id, reserved, data), or None: too small, or it would not get a quarter smaller.
fn pack_payload(pay: &[u8]) -> Option<Vec<u8>> {
    let data = pay.get(6..)?;
    if data.len() < MIN || pay[2..6] != [0; 4] || u32::try_from(data.len()).is_err() {
        return None;
    }
    if data.len() > 2 * SAMPLE {
        deflate(&data[..SAMPLE], SAMPLE * 7 / 8)?; // already compressed data shows here
    }
    let mut v = deflate(data, data.len() / 4 * 3)?;
    v[..2].copy_from_slice(&pay[..2]);
    v[2..6].copy_from_slice(&MAGIC.to_le_bytes());
    v[6..10].copy_from_slice(&(data.len() as u32).to_le_bytes());
    v.shrink_to_fit();
    Some(v)
}

/// Packs the movie's large embedded data (right after loading, nothing shares the body yet). A refused block leaves the
/// movie as it is. Returns the number of tags packed.
pub fn pack(core: &mut Vec<u8>, segs: &mut Segments) -> usize {
    pack_with(core, segs, false)
}
/// `pack` for the root movie: its program (ABC) too. (Not for a movie loaded by a running game: taking the program apart
/// needs its whole size once more for a moment, which only the start of a game surely has.)
pub fn pack_root(core: &mut Vec<u8>, segs: &mut Segments) -> usize {
    pack_with(core, segs, ABC_ON.load(Relaxed))
}
fn pack_with(core: &mut Vec<u8>, segs: &mut Segments, abc: bool) -> usize {
    if !ON.load(Relaxed) && !abc {
        return 0;
    }
    let (mut work, mut n, mut before, mut after) = (0usize, 0usize, 0usize, 0usize);
    let r = crate::wiiflash_seg::rewrite_top(core, segs, &mut |code, pay| {
        if abc && matches!(code, 72 | 82) {
            let v = abc::pack_payload(code, pay)?;
            for (c, v) in abc::STATS.iter().zip([1, pay.len() >> 10, v.len() >> 10]) {
                c.fetch_add(v as u32, Relaxed);
            }
            return Some(v);
        }
        if !ON.load(Relaxed) || code != CODE || pay.len() < 6 {
            return None;
        }
        if pay[2..6] == MAGIC.to_le_bytes() {
            let mut v = pay.to_vec();
            v[2..6].fill(0);
            return Some(v);
        }
        if work + pay.len() > MAX_WORK {
            return None;
        }
        work += pay.len();
        let v = pack_payload(pay)?;
        n += 1;
        before += pay.len();
        after += v.len();
        Some(v)
    });
    match r {
        Ok(_) => {
            for (c, v) in STATS.iter().zip([n, before >> 10, after >> 10]) {
                c.fetch_add(v as u32, Relaxed);
            }
            n
        }
        Err(BuildError::Memory | BuildError::Io(_)) => 0,
    }
}

/// Of a tag payload (id, reserved, ...): the original length of its data when it is packed.
#[inline]
pub fn packed_len(pay: &[u8]) -> Option<usize> {
    let p = pay.get(..10)?;
    (p[2..6] == MAGIC.to_le_bytes()).then(|| u32::from_le_bytes([p[6], p[7], p[8], p[9]]) as usize)
}

/// The original data of a packed tag's `body` (what follows the reserved field): `len` bytes appended to `out`'s
/// `skip` leading zero bytes. None = no memory.
pub fn unpack(body: &[u8], len: usize, skip: usize) -> Option<Vec<u8>> {
    let r = (|| {
        let z = body.get(4..)?;
        let mut out = Vec::new();
        out.try_reserve_exact(skip + len).ok()?;
        out.resize(skip + len, 0);
        let mut d: Vec<DecompressorOxide> = Vec::new();
        d.try_reserve_exact(1).ok()?;
        d.push(DecompressorOxide::new());
        let (st, _, n) = decompress(&mut d[0], z, &mut out[skip..], 0, TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
        (st == TINFLStatus::Done && n == len).then_some(out)
    })();
    STATS[if r.is_some() { 3 } else { 4 }].fetch_add(1, Relaxed);
    r
}

/// The original payload of a packed tag (LoaderInfo.bytes); Ok(None) = not a packed tag.
pub fn expand_payload(code: u16, pay: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if let Some(at) = abc::data_at(code, pay).filter(|&at| abc::is_packed(&pay[at..])) {
        return abc::whole(&pay[at..], &pay[..at]).map(Some).ok_or_else(|| "no memory for the program".to_string());
    }
    let Some(len) = (if code == CODE { packed_len(pay) } else { None }) else { return Ok(None) };
    let mut v = unpack(&pay[6..], len, 6).ok_or_else(|| "no memory for embedded data".to_string())?;
    v[..2].copy_from_slice(&pay[..2]);
    Ok(Some(v))
}

pub fn line() -> String {
    let s: Vec<u32> = STATS.iter().map(|c| c.load(Relaxed)).collect();
    let a: Vec<u32> = abc::STATS.iter().map(|c| c.load(Relaxed)).collect();
    format!("embedded data kept compressed {}: {} files, {} -> {} KiB, given back {} (failed {})", if ON.load(Relaxed) { "on" } else { "off" }, s[0], s[1], s[2], s[3], s[4])
        + &format!(" | program kept compressed {}: {} tags, {} -> {} KiB, methods read {}, blocks unpacked {}, refused {}", if ABC_ON.load(Relaxed) { "on" } else { "off" }, a[0], a[1], a[2], a[3], a[4], a[5])
}

pub static ABC_ON: AtomicBool = AtomicBool::new(true);
/// The program (ABC) of a game: read whole once, when its tag runs, and then only method by method, each time a method runs
/// for the first time. It is kept as raw deflate blocks of `BLOCK` original bytes; a method's bytecode is taken from the
/// one or few blocks it lies in, the last `SLOTS` of which are remembered (methods of a class lie side by side).
///
/// Packed ABC data (in the tag's payload, after the flags and the name): MAGIC | original length (u32) | end of each
/// block's stream, from the first stream's start (u32 each) | streams. An ABC starts with its version (16.46), never MAGIC.
pub mod abc {
    use super::*;
    pub const MAGIC: [u8; 8] = *b"\xffWiiABC1";
    pub const BLOCK: usize = 16 << 10;
    pub const SLOTS: usize = 3;
    /// Smallest / largest ABC packed.
    pub const MIN: usize = 128 << 10;
    pub const MAX: usize = 6 << 20;
    /// [tags packed, KiB before, KiB after, methods read, blocks unpacked, refused for lack of memory]
    pub static STATS: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

    /// Where the ABC starts in the payload of a DoABC (72: at once) / DoABC2 (82: after flags and name) tag.
    pub fn data_at(code: u16, pay: &[u8]) -> Option<usize> {
        match code {
            72 => Some(0),
            82 => pay.get(4..)?.iter().position(|&b| b == 0).map(|n| 5 + n),
            _ => None,
        }
    }
    fn u32_at(d: &[u8], at: usize) -> Option<usize> {
        d.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
    #[inline]
    pub fn is_packed(data: &[u8]) -> bool {
        data.starts_with(&MAGIC)
    }
    pub(super) fn pack_payload(code: u16, pay: &[u8]) -> Option<Vec<u8>> {
        let at = data_at(code, pay)?;
        let d = pay.get(at..)?;
        if !(MIN..=MAX).contains(&d.len()) || is_packed(d) {
            return None;
        }
        let n = d.len().div_ceil(BLOCK);
        let first = at + 12 + 4 * n;
        let mut out: Vec<u8> = Vec::new();
        out.try_reserve_exact(first + d.len() / 4 * 3).ok()?;
        {
            let mut probe: Vec<u8> = Vec::new();
            probe.try_reserve_exact(STATE_ROOM).ok()?;
        }
        let mut room: Vec<u8> = Vec::new();
        room.try_reserve_exact(BLOCK + 256).ok()?;
        room.resize(BLOCK + 256, 0);
        out.extend_from_slice(&pay[..at]);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&(d.len() as u32).to_le_bytes());
        out.resize(first, 0);
        let mut c = Box::new(CompressorOxide::new(create_comp_flags_from_zip_params(LEVEL, 0, 0)));
        for (i, b) in d.chunks(BLOCK).enumerate() {
            c.reset();
            let (st, used, len) = compress(&mut c, b, &mut room, TDEFLFlush::Finish);
            if st != TDEFLStatus::Done || used != b.len() || out.len() + len > out.capacity() {
                return None; // not worth it
            }
            out.extend_from_slice(&room[..len]);
            let end = (out.len() - first) as u32;
            out[at + 12 + 4 * i..at + 16 + 4 * i].copy_from_slice(&end.to_le_bytes());
        }
        out.shrink_to_fit();
        Some(out)
    }
    fn inflater() -> Option<Vec<DecompressorOxide>> {
        let mut d: Vec<DecompressorOxide> = Vec::new();
        d.try_reserve_exact(1).ok()?;
        d.push(DecompressorOxide::new());
        Some(d)
    }
    /// Block `i` of the packed `data` into `out` (exactly its original length).
    fn block(data: &[u8], i: usize, d: &mut DecompressorOxide, out: &mut [u8]) -> Option<()> {
        let n = u32_at(data, 8)?.div_ceil(BLOCK);
        let first = 12 + 4 * n;
        let from = if i == 0 { 0 } else { u32_at(data, 12 + 4 * (i - 1))? };
        let z = data.get(first + from..first + u32_at(data, 12 + 4 * i)?)?;
        *d = DecompressorOxide::new();
        let (st, _, got) = decompress(d, z, out, 0, TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
        STATS[4].fetch_add(1, Relaxed);
        (st == TINFLStatus::Done && got == out.len()).then_some(())
    }
    /// `before` + the original ABC. None = no memory (or damaged data).
    pub fn whole(data: &[u8], before: &[u8]) -> Option<Vec<u8>> {
        let r = (|| {
            let len = u32_at(data, 8).filter(|&l| l <= MAX)?;
            let mut out = Vec::new();
            out.try_reserve_exact(before.len() + len).ok()?;
            out.extend_from_slice(before);
            out.resize(before.len() + len, 0);
            let mut d = inflater()?;
            for (i, b) in out[before.len()..].chunks_mut(BLOCK).enumerate() {
                block(data, i, &mut d[0], b)?;
            }
            Some(out)
        })();
        if r.is_none() {
            STATS[5].fetch_add(1, Relaxed);
        }
        r
    }
    /// The blocks unpacked last (owned by the program's translation unit, freed with it).
    #[derive(Default)]
    pub struct Cache {
        slots: Vec<(u32, u32, Vec<u8>)>, // (block, last use, bytes)
        now: u32,
        d: Vec<DecompressorOxide>,
    }
    impl Clone for Cache {
        fn clone(&self) -> Self {
            Self::default()
        }
    }
    impl Cache {
        /// Original bytes `at..at + len`. None = no memory (or a range outside the data).
        pub fn read(&mut self, data: &[u8], at: usize, len: usize) -> Option<Vec<u8>> {
            STATS[3].fetch_add(1, Relaxed);
            let r = self.read_in(data, at, len);
            if r.is_none() {
                STATS[5].fetch_add(1, Relaxed);
                *self = Self::default(); // its memory helps the caller's second try
            }
            r
        }
        fn read_in(&mut self, data: &[u8], at: usize, len: usize) -> Option<Vec<u8>> {
            let total = u32_at(data, 8)?;
            let end = at.checked_add(len).filter(|&e| e <= total)?;
            let mut out = Vec::new();
            out.try_reserve_exact(len).ok()?;
            let mut p = at;
            while p < end {
                let i = p / BLOCK;
                let b = self.get(data, i, (total - i * BLOCK).min(BLOCK))?;
                let n = (end - p).min(BLOCK - p % BLOCK);
                out.extend_from_slice(b.get(p % BLOCK..p % BLOCK + n)?);
                p += n;
            }
            Some(out)
        }
        fn get(&mut self, data: &[u8], i: usize, len: usize) -> Option<&[u8]> {
            self.now = self.now.wrapping_add(1);
            let k = match self.slots.iter().position(|s| s.0 == i as u32) {
                Some(k) => k,
                None => {
                    if self.d.is_empty() {
                        self.d = inflater()?;
                    }
                    let k = if self.slots.len() < SLOTS {
                        let mut v = Vec::new();
                        v.try_reserve_exact(BLOCK).ok()?;
                        self.slots.try_reserve_exact(SLOTS - self.slots.len()).ok()?;
                        self.slots.push((u32::MAX, 0, v));
                        self.slots.len() - 1
                    } else {
                        let now = self.now;
                        (0..SLOTS).max_by_key(|&k| now.wrapping_sub(self.slots[k].1))?
                    };
                    let s = &mut self.slots[k];
                    s.0 = u32::MAX;
                    s.2.resize(len, 0);
                    block(data, i, &mut self.d[0], &mut s.2)?;
                    s.0 = i as u32;
                    k
                }
            };
            self.slots[k].1 = self.now;
            Some(&self.slots[k].2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tag(id: u16, reserved: u32, data: &[u8]) -> Vec<u8> {
        let mut p = id.to_le_bytes().to_vec();
        p.extend_from_slice(&reserved.to_le_bytes());
        p.extend_from_slice(data);
        p
    }
    #[test]
    fn m156_program_comes_back_exactly() {
        let mut x = 7u32;
        let mut noise = move || { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x };
        let code: Vec<u8> = (0..abc::MIN * 3 + 777).map(|i| if i % 3 == 0 { noise() as u8 } else { [0xd0, 0x30, 0x60, 0x47][i % 4] }).collect();
        for (code_no, head) in [(72u16, vec![]), (82, b"\x01\0\0\0frame1\0".to_vec()), (82, vec![0; 5])] {
            let mut p = head.clone();
            p.extend_from_slice(&code);
            let z = abc::pack_payload(code_no, &p).expect("smaller");
            assert!(z.len() < p.len() * 3 / 4 + 100 && z.starts_with(&head));
            let d = &z[head.len()..];
            assert!(abc::is_packed(d) && !abc::is_packed(&code));
            assert_eq!(abc::whole(d, &[]).unwrap(), code);
            assert_eq!(expand_payload(code_no, &z).unwrap().unwrap(), p);
            assert_eq!(expand_payload(code_no, &p).unwrap(), None);
            assert!(abc::pack_payload(code_no, &z).is_none(), "never twice");
            let mut c = abc::Cache::default();
            for _ in 0..3000 {
                let at = noise() as usize % code.len();
                let len = (noise() as usize % if noise() % 9 == 0 { 70_000 } else { 900 }).min(code.len() - at);
                assert_eq!(c.read(d, at, len).unwrap(), &code[at..at + len]);
            }
            assert_eq!(c.read(d, code.len(), 0).unwrap(), b"");
            assert!(c.read(d, code.len() - 5, 6).is_none(), "outside");
            assert!(abc::whole(&d[..d.len() / 2], &[]).is_none(), "a cut stream is refused");
        }
        let hard: Vec<u8> = (0..abc::MIN + 5).map(|_| noise() as u8).collect();
        assert!(abc::pack_payload(72, &hard).is_none());
        assert!(abc::pack_payload(72, &code[..abc::MIN - 1]).is_none());
        assert!(abc::pack_payload(82, b"\x01\0\0\0noend").is_none());
    }
    #[test]
    fn m156_embedded_data_comes_back_exactly() {
        let mut x = 1u32;
        let mut noise = || { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x };
        let text: Vec<u8> = (0..90_000u32).flat_map(|i| format!("{{\"id\":{},\"w\":{}}},\r\n", i % 977, noise() % 50).into_bytes()).take(700_001).collect();
        let hard: Vec<u8> = (0..70_000).map(|_| noise() as u8).collect();
        for d in [&text[..], &text[..MIN], &vec![0u8; 100_000][..], &text[..2 * SAMPLE + 1]] {
            let p = tag(77, 0, d);
            let z = pack_payload(&p).expect("text gets smaller");
            assert!(z.len() < p.len() * 3 / 4 + 16);
            assert_eq!(packed_len(&z), Some(d.len()));
            assert_eq!(unpack(&z[6..], d.len(), 0).unwrap(), d);
            assert_eq!(expand_payload(CODE, &z).unwrap().unwrap(), p);
            assert_eq!(expand_payload(CODE, &p).unwrap(), None);
        }
        assert!(pack_payload(&tag(1, 0, &hard)).is_none());
        assert!(pack_payload(&tag(1, 0, &hard[..5000])).is_none());
        assert!(pack_payload(&tag(1, 0, &text[..MIN - 1])).is_none());
        assert!(pack_payload(&tag(1, 5, &text)).is_none(), "a reserved field in use is left alone");
        assert!(pack_payload(&[1, 0]).is_none());
        // a cut stream is refused, never wrong data
        let z = pack_payload(&tag(1, 0, &text)).unwrap();
        assert!(unpack(&z[6..z.len() / 2], text.len(), 0).is_none());
    }
}
