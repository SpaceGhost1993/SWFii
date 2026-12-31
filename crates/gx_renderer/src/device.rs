//! The minimal GX-level device interface used by the Ruffle backend.
//!
//! `DrawParams` is `#[repr(C)]` and shared byte-for-byte with `c/wiigx.h`
//! (`wgx_draw_params`); the Wii device passes it straight to C. All numeric
//! quantization (colour-transform -> TEV register values) happens in Rust
//! (`quantize_color_transform`), so the PC `SoftDevice` sees exactly the values
//! the Wii TEV receives.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ptr::NonNull;

/// One vertex in GX array layout: POS (2 x f32) followed by CLR0 (RGBA8).
/// 12-byte stride; matches `wgx_vertex` in c/wiigx.h.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GxVertex {
    pub x: f32,
    pub y: f32,
    pub rgba: [u8; 4],
}
const _: () = assert!(size_of::<GxVertex>() == 12);

pub mod prim {
    pub const TRIANGLES: u8 = 0;
    pub const LINES: u8 = 1;
    pub const LINESTRIP: u8 = 2;
}
/// Mission 146 (G): GX display lists for hot cached indexed draws.
///
/// `dl_build` writes exactly the FIFO bytes `draw_indexed_arrays` (wiigx.c) emits between its state setup and the end
/// of the draw: per chunk (same chunking: whole primitives, line strips continued by repeating the last index) the
/// primitive command byte (GX primitive | vertex format 0), the big-endian u16 vertex count and one 32-bit word per
/// index (position index in the high half, colour index in the low half: the M111 layout), then GX_NOP (0) padding to a
/// multiple of 32 bytes (GX_CallDispList requirement). The device then sets the same state/arrays and calls the list
/// instead of writing the indices through the FIFO (no per-draw CPU read of the index array, no FIFO stores for them).
pub mod dl {
    use super::prim;
    /// GX primitive command byte (vertex format 0).
    pub fn command(p: u8) -> u8 {
        match p {
            prim::LINES => 0xA8,
            prim::LINESTRIP => 0xB0,
            _ => 0x90,
        }
    }
    fn chunk_max(p: u8) -> usize {
        match p {
            prim::TRIANGLES => 65532,
            prim::LINES => 65534,
            _ => 65535,
        }
    }
    /// Chunks (start, count) exactly as the indexed draw submits them.
    pub fn chunks(p: u8, nidx: usize) -> Vec<(usize, usize)> {
        let (max, mut off, mut v) = (chunk_max(p), 0usize, Vec::new());
        while off < nidx {
            let n = (nidx - off).min(max);
            v.push((off, n));
            let step = if p == prim::LINESTRIP && off + n < nidx { n - 1 } else { n };
            off += step;
        }
        v
    }
    /// Bytes of the list (padded to 32).
    pub fn bytes(p: u8, nidx: usize) -> usize {
        chunks(p, nidx).iter().map(|&(_, n)| 3 + 4 * n).sum::<usize>().next_multiple_of(32)
    }
    /// Writes the list into `out` (at least `bytes(p, idx.len())` long). None = the draw would be refused by the
    /// indexed path (index out of range, partial primitive, too many vertices, empty).
    pub fn build(p: u8, idx: &[u16], nverts: usize, out: &mut [u8]) -> Option<usize> {
        let nidx = idx.len();
        if nidx == 0 || nverts > 65536 || (p == prim::TRIANGLES && nidx % 3 != 0) || (p == prim::LINES && nidx % 2 != 0) {
            return None;
        }
        if idx.iter().any(|&i| i as usize >= nverts) {
            return None;
        }
        let size = bytes(p, nidx);
        if out.len() < size {
            return None;
        }
        let mut k = 0usize;
        for (off, n) in chunks(p, nidx) {
            out[k] = command(p);
            out[k + 1..k + 3].copy_from_slice(&(n as u16).to_be_bytes());
            k += 3;
            for &i in &idx[off..off + n] {
                let w = ((i as u32) << 16) | i as u32;
                out[k..k + 4].copy_from_slice(&w.to_be_bytes());
                k += 4;
            }
        }
        out[k..size].fill(0);
        Some(size)
    }
    /// PC check: the indices a list submits (chunk repeats included), decoded back.
    pub fn decode(list: &[u8]) -> Vec<(u8, Vec<u16>)> {
        let (mut k, mut v) = (0usize, Vec::new());
        while k < list.len() && list[k] != 0 {
            let cmd = list[k];
            let n = u16::from_be_bytes([list[k + 1], list[k + 2]]) as usize;
            k += 3;
            let mut ids = Vec::with_capacity(n);
            for _ in 0..n {
                let w = u32::from_be_bytes([list[k], list[k + 1], list[k + 2], list[k + 3]]);
                assert_eq!(w >> 16, w & 0xffff);
                ids.push(w as u16);
                k += 4;
            }
            v.push((cmd, ids));
        }
        v
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn m146_dl_roundtrip_and_chunks() {
            for p in [prim::TRIANGLES, prim::LINES, prim::LINESTRIP] {
                for n in [3usize, 6, 30, 65532, 65535, 70002, 131070] {
                    let n = match p { prim::TRIANGLES => n / 3 * 3, prim::LINES => n / 2 * 2, _ => n };
                    let idx: Vec<u16> = (0..n).map(|i| (i * 7 % 1000) as u16).collect();
                    let mut out = vec![0xEEu8; bytes(p, n)];
                    let size = build(p, &idx, 1000, &mut out).unwrap();
                    assert_eq!(size % 32, 0);
                    let d = decode(&out[..size]);
                    // Every chunk is what the FIFO path would emit for it.
                    let ch = chunks(p, n);
                    assert_eq!(d.len(), ch.len());
                    for ((cmd, ids), (off, cnt)) in d.iter().zip(ch) {
                        assert_eq!(*cmd, command(p));
                        assert_eq!(ids.as_slice(), &idx[off..off + cnt]);
                    }
                    assert!(out[..size].iter().rev().take_while(|&&b| b == 0).count() < 32 + 4);
                }
            }
            assert!(build(prim::TRIANGLES, &[0, 1, 5], 5, &mut [0; 64]).is_none());
            assert!(build(prim::TRIANGLES, &[0, 1], 5, &mut [0; 64]).is_none());
        }
    }
}
pub mod blend {
    /// src*srcA + dst*(1-srcA): straight-alpha colours (shapes, gradients).
    pub const NORMAL: u8 = 0;
    /// src + dst*(1-srcA): premultiplied textures (Ruffle bitmaps are premultiplied).
    pub const PREMULTIPLIED: u8 = 1;
    pub const ADD: u8 = 2;
    pub const MULTIPLY: u8 = 3;
    pub const SCREEN: u8 = 4;
    pub const SUBTRACT: u8 = 5;
    pub const ADD_PREMULTIPLIED: u8 = 6;
    /// Mission 143 (E1): Flash Invert: dst*(1-srcA) + (1-dst)*srcA (the source colour is not used); destination alpha
    /// kept. GX: a last TEV stage makes the colour the alpha, blended INVDSTCLR / INVSRCALPHA.
    /// (7 is taken: the C side's internal "no defined mode" value, e.g. the M60 render-to-texture clear quad.)
    pub const INVERT: u8 = 9;
    /// Mission 144 (I1): Flash Difference over an opaque destination: |C*a - a*D| + (1-a)*D (straight colour; the GX
    /// side reads D from a copy of the EFB taken when the Difference group starts, GxDevice::m144_diff_backdrop).
    pub const DIFFERENCE: u8 = 10;
    /// Mission 144 (I1): Difference of a premultiplied texture: |Cp - a*D| + (1-a)*D.
    pub const DIFFERENCE_PREMULTIPLIED: u8 = 11;
}
pub mod zmode {
    /// No depth compare, no depth write.
    pub const OFF: u8 = 0;
    /// Always pass, write `zlevel` (draw mask into the depth "stencil").
    pub const WRITE: u8 = 1;
    /// Pass only where stored level == `zlevel`; no write (masked content).
    pub const TEST_EQUAL: u8 = 2;
}
pub mod wrap {
    pub const CLAMP: u8 = 0;
    pub const REPEAT: u8 = 1;
    pub const MIRROR: u8 = 2;
}

/// Everything one GX draw needs. Layout mirrors `wgx_draw_params` (c/wiigx.h).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DrawParams {
    /// Position matrix: x' = m0*x + m2*y + m4 ; y' = m1*x + m3*y + m5 (pixels).
    pub m: [f32; 6],
    /// TEV C1 (multiply), 0..=255 per channel (255 = 1.0).
    pub mul: [i16; 4],
    /// TEV C2 (add), -1023..=1023 per channel (255 = 1.0).
    pub add: [i16; 4],
    pub blend: u8,
    pub zmode: u8,
    pub color_write: u8,
    pub prim: u8,
    pub zlevel: u32,
    /// GX RGBA8 tiled texture data (32-byte aligned, cache-flushed) or null.
    pub tex: *const u8,
    pub tex_w: u16,
    pub tex_h: u16,
    pub wrap_s: u8,
    pub wrap_t: u8,
    pub linear: u8,
    pub _pad: u8,
    /// Texgen from object-space position: s = t0*x + t1*y + t2 ; t = t3*x + t4*y + t5.
    pub tm: [f32; 6],
}
#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<DrawParams>() == 84);

impl DrawParams {
    pub fn new(m: [f32; 6]) -> Self {
        Self {
            m,
            mul: [255; 4],
            add: [0; 4],
            blend: blend::NORMAL,
            zmode: zmode::OFF,
            color_write: 1,
            prim: prim::TRIANGLES,
            zlevel: 0,
            tex: std::ptr::null(),
            tex_w: 0,
            tex_h: 0,
            wrap_s: wrap::CLAMP,
            wrap_t: wrap::CLAMP,
            linear: 1,
            _pad: 0,
            tm: [0.0; 6],
        }
    }
}

/// Mission 51: `DrawParams::_pad` value marking a draw of a PREMULTIPLIED texture whose colour transform is given in
/// premultiplied form (see `premultiplied_color_transform`). The device then computes, per colour channel,
///   rgb' = min(clamp(tex_rgb * mul + max(add, 0) * tex_a - max(-add, 0) * tex_a), a')   with  a' = tex_a * mul_a + add_a
/// (GX: 1 + up to 2 + 2 TEV stages). Other draws keep `tex * mul + add` in one stage. Mask writes use 1 and 2 (no texture).
pub const PAD_PREMUL_CT: u8 = 3;

/// Mission 51: Flash applies a colour transform to UNPREMULTIPLIED colour (Ruffle's bitmap shader: rgb / a, then
/// * mult + add, clamp, then * the new alpha; fully transparent texels stay transparent). WiiFlash textures are
/// premultiplied, so `tex * mul + add` put the add term on transparent texels too (a white tint of a bitmap became a
/// solid white rectangle) and ignored the alpha multiplier for the colour (faded bitmaps too bright).
/// For an alpha offset add_a = 0 the Flash result can be written exactly in premultiplied form:
///   a' = a * ma ;  rgb' = clamp(u * m + add) * a' = min(max(p * (m * ma) + (add * ma) * a, 0), a')   (u = p / a)
/// so mul.rgb becomes m * ma and add.rgb becomes add * ma (limited to +-1.0: larger values reach the same clamp).
/// With add_a != 0 the colour needs p / a, which TEV cannot divide; the same form is used and the draw is counted as
/// an approximation (returned flag).
pub fn premultiplied_color_transform(mul: [i16; 4], add: [i16; 4]) -> ([i16; 4], [i16; 4], bool) {
    let ma = mul[3] as i32;
    let rdiv = |x: i32| if x >= 0 { (x + 127) / 255 } else { -((-x + 127) / 255) };
    let mut m = mul;
    let mut a = add;
    for k in 0..3 {
        m[k] = rdiv(mul[k] as i32 * ma).clamp(0, 255) as i16;
        a[k] = rdiv(add[k] as i32 * ma).clamp(-255, 255) as i16;
    }
    (m, a, add[3] != 0)
}

/// Converts a Ruffle colour transform to TEV register values.
/// GX TEV computes `a*(1-c) + b*c + d` where a, b, c are UNSIGNED 8-bit and
/// only d is signed 10-bit. We use b = vertex/texture colour, c = C1 (mult),
/// d = C2 (add). Multipliers outside [0, 1] therefore cannot be represented in
/// one stage: they are clamped and the return flag reports the approximation.
pub fn quantize_color_transform(mul: [f32; 4], add: [f32; 4]) -> ([i16; 4], [i16; 4], bool) {
    let mut m = [0i16; 4];
    let mut a = [0i16; 4];
    let mut approx = false;
    for i in 0..4 {
        if mul[i] < -0.002 || mul[i] > 1.002 {
            approx = true;
        }
        m[i] = (mul[i] * 255.0).round().clamp(0.0, 255.0) as i16;
        a[i] = (add[i] * 255.0).round().clamp(-1023.0, 1023.0) as i16;
    }
    (m, a, approx)
}

/// Vertex data or texels that the GPU reads by DMA: 32-byte aligned (GX
/// requirement for textures and recommended for vertex arrays), zero-filled,
/// and written back from the CPU data cache by `flush()` before GPU use.
pub struct AlignedBuf {
    ptr: NonNull<u8>,
    len: usize,
}
/// Mission 99: KiB of AlignedBuf memory freed so far (wrapping): a failed texture rebuild is retried early once at
/// least its size has been freed since (backend::m99g).
pub static M99_FREED_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 99 PC diagnostics only: true = every AlignedBuf of >= 64 KiB asked for while M99_IN_REBUILD is set fails.
pub static M99_SIM_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static M99_IN_REBUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[inline]
fn m99_sim_refuses(len: usize) -> bool {
    len >= 64 << 10
        && M99_SIM_FAIL.load(std::sync::atomic::Ordering::Relaxed)
        && M99_IN_REBUILD.load(std::sync::atomic::Ordering::Relaxed)
}
/// Mission 99: can a texture of `tex` bytes (GX alignment) and, if `rgba` > 0, an RGBA image of `rgba` bytes be
/// allocated at the same time right now? Both are allocated (not zeroed) and freed at once.
/// Mission 138 (A, window eviction): the allocator's GX region free blocks (host address, size) in address order, set by
/// the main crate when its region is installed (Wii, PC Wii model). Unset = no window eviction (M134 behaviour).
pub static M138_SPANS: std::sync::OnceLock<fn(&mut [(usize, usize)]) -> usize> = std::sync::OnceLock::new();

pub fn m99_probe(tex: usize, rgba: usize) -> bool {
    // PC simulation: the probe stands for the rebuild's own allocation (it runs only for rebuilds).
    if tex >= 64 << 10 && M99_SIM_FAIL.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let Ok(lt) = Layout::from_size_align(tex.max(1).next_multiple_of(AlignedBuf::ALIGN), AlignedBuf::ALIGN) else { return false };
    let pt = unsafe { std::alloc::alloc(lt) };
    if pt.is_null() {
        return false;
    }
    let mut ok = true;
    if rgba > 0 {
        match Layout::from_size_align(rgba, 1) {
            Ok(lr) => {
                let pr = unsafe { std::alloc::alloc(lr) };
                if pr.is_null() {
                    ok = false;
                } else {
                    unsafe { dealloc(pr, lr) };
                }
            }
            Err(_) => ok = false,
        }
    }
    unsafe { dealloc(pt, lt) };
    ok
}
impl AlignedBuf {
    pub const ALIGN: usize = 32;
    pub fn new(len: usize) -> Option<Self> {
        if m99_sim_refuses(len) {
            return None;
        }
        let size = len.max(1).next_multiple_of(Self::ALIGN);
        let layout = Layout::from_size_align(size, Self::ALIGN).ok()?;
        let p = unsafe { alloc_zeroed(layout) };
        NonNull::new(p).map(|ptr| Self { ptr, len })
    }
    /// Mission 53: a buffer that owns no memory (length 0, dangling pointer, no allocation). It stands in for a cache
    /// texture's buffer while that buffer is lent to the CPU renderer (see GxRenderBackend::cache_render_in_place);
    /// it is never given to GX, and dropping it frees nothing.
    pub fn stand_in() -> Self {
        Self { ptr: NonNull::dangling(), len: 0 }
    }
    /// Mission 53: true for `stand_in()` (no memory behind it).
    pub fn is_stand_in(&self) -> bool {
        self.ptr == NonNull::dangling()
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn as_ptr(&self) -> *const u8 {
        self.ptr.as_ptr()
    }
    pub fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // Mission 110 (check mode only): a CPU write into memory the in-flight frame reads is a violation.
        if crate::m110::checking() && self.len != 0 {
            crate::m110::check(self.ptr.as_ptr() as usize, self.len, 1);
        }
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
    /// Mission 110, PC simulated GPU only: a non-owning view of `len` bytes at `ptr` (a buffer recorded by a deferred
    /// draw), never dropped (ManuallyDrop), so replaying a draw reads exactly the memory the Wii GPU would read then.
    ///
    /// # Safety
    /// `ptr` must be 32-byte aligned; the caller only reads through it, as the GPU would.
    pub unsafe fn m110_view(ptr: *const u8, len: usize) -> std::mem::ManuallyDrop<Self> {
        std::mem::ManuallyDrop::new(Self { ptr: NonNull::new(ptr as *mut u8).unwrap_or(NonNull::dangling()), len })
    }
    /// Capacity rounded to whole 32-byte cache lines (what `flush` writes back).
    pub fn capacity(&self) -> usize {
        self.len.max(1).next_multiple_of(Self::ALIGN)
    }
}
impl Drop for AlignedBuf {
    fn drop(&mut self) {
        if self.is_stand_in() {
            return;
        }
        let layout = Layout::from_size_align(self.capacity(), Self::ALIGN).unwrap();
        // Mission 110 (check mode only): freeing memory the in-flight frame reads is a violation; the freed memory is
        // poisoned so a late GPU read would draw visibly wrong pixels.
        if crate::m110::checking() {
            crate::m110::check(self.ptr.as_ptr() as usize, self.capacity(), 0);
            unsafe { std::ptr::write_bytes(self.ptr.as_ptr(), crate::m110::POISON, self.capacity()) };
            crate::m110::POISONED_KIB.fetch_add((self.capacity() >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
        }
        M99_FREED_KIB.fetch_add((self.capacity() >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
        unsafe { dealloc(self.ptr.as_ptr(), layout) }
    }
}

#[derive(Clone, Copy)]
pub enum Verts<'a> {
    /// Vertex array in DMA memory (`AlignedBuf` of `GxVertex`) + 16-bit indices.
    /// Mission 144 (F2): `uni: Some(rgba)` = compact layout: `count` positions of 8 bytes (f32 x, f32 y), then the one
    /// colour every vertex has (4 bytes at `count * 8`); the GX reads that colour through a stride-0 colour array.
    Indexed { buf: &'a AlignedBuf, count: usize, idx: &'a [u16], uni: Option<[u8; 4]> },
    /// Small per-call geometry written directly into the GX FIFO.
    Direct(&'a [GxVertex]),
}

/// Mission 144 (F2): bytes of an indexed vertex array of `count` vertices (compact: positions + one colour).
pub const fn indexed_bytes(count: usize, uni: bool) -> usize {
    if uni { count * 8 + 4 } else { count * 12 }
}
/// Mission 144 (F2): vertex `i` of an indexed array (either layout). `i < count` and `buf` holds the layout's bytes.
#[inline]
pub fn indexed_vertex(buf: &AlignedBuf, count: usize, uni: Option<[u8; 4]>, i: usize) -> GxVertex {
    debug_assert!(i < count && buf.len() >= indexed_bytes(count, uni.is_some()));
    match uni {
        None => unsafe { *(buf.as_ptr() as *const GxVertex).add(i) },
        Some(rgba) => {
            let p = unsafe { *(buf.as_ptr() as *const [f32; 2]).add(i) };
            GxVertex { x: p[0], y: p[1], rgba }
        }
    }
}
/// Mission 144 (F2): the vertices as `GxVertex` (borrowed for the 12-byte layout; built for the compact one: PC
/// devices and CPU paths only, the Wii draws the compact array directly).
pub fn indexed_vertices(buf: &AlignedBuf, count: usize, uni: Option<[u8; 4]>) -> std::borrow::Cow<'_, [GxVertex]> {
    match uni {
        None => std::borrow::Cow::Borrowed(unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const GxVertex, count) }),
        Some(_) => std::borrow::Cow::Owned((0..count).map(|i| indexed_vertex(buf, count, uni, i)).collect()),
    }
}
/// Mission 144 (F2): object bounds of an indexed array without building vertices.
pub fn indexed_bounds(buf: &AlignedBuf, count: usize, uni: Option<[u8; 4]>) -> Option<[f32; 4]> {
    match uni {
        None => object_bounds(unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const GxVertex, count) }),
        Some(_) => {
            let ps = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const [f32; 2], count) };
            let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
            for q in ps {
                if !q[0].is_finite() || !q[1].is_finite() { return None; }
                b = [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])];
            }
            if ps.is_empty() { None } else { Some(b) }
        }
    }
}

/// Mission 23: a game frame narrower than the mode's 640, shown 1:1 by the VI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayFrame {
    /// EFB, display copy and XFB width, and also the VI window width. A multiple of 16.
    pub fb: u32,
    /// VI window origin in the 720-sample line.
    pub vi_x: u32,
    /// Logical range mapped onto the EFB.
    pub left: f32,
    pub width: f32,
}
/// The 16:9 path: logical viewport width and the VI samples it fills.
pub const WIDE_LOGICAL_W: f64 = 854.0;
pub const WIDE_VI_W: f64 = 704.0;
const VI_LINE: f64 = 720.0;
const MIN_FRAME: f64 = 320.0;
/// EFB samples per logical pixel when the VI runs 1:1.
pub const ADAPTIVE_SCALE: f32 = (WIDE_VI_W / WIDE_LOGICAL_W) as f32;

/// The 1:1 frame for a centred stage at `left`, `width` in the 854 logical viewport, or None when
/// the normal frame must stay: the stage needs more than the 640 samples an EFB has, or is off centre.
/// The window sits where the normal frame shows that logical range, so nothing moves on screen.
pub fn adaptive_frame(left: f64, width: f64) -> Option<DisplayFrame> {
    if !left.is_finite() || !width.is_finite() || width <= 0.0 { return None; }
    if (left + width / 2.0 - WIDE_LOGICAL_W / 2.0).abs() > 1.0 { return None; }
    let samples = width * WIDE_VI_W / WIDE_LOGICAL_W;
    if samples > 640.0 + 1e-6 { return None; }
    let fb = (((samples - 1e-6) / 16.0).ceil() * 16.0).max(MIN_FRAME);
    let efb_left = (WIDE_VI_W - fb) / 2.0; // whole: 704 and fb are multiples of 16, so glyph snapping stays on the pixel grid
    Some(DisplayFrame {
        fb: fb as u32,
        vi_x: ((VI_LINE - fb) / 2.0) as u32,
        left: (efb_left * WIDE_LOGICAL_W / WIDE_VI_W) as f32,
        width: (fb * WIDE_LOGICAL_W / WIDE_VI_W) as f32,
    })
}

/// Mission 26: the screen lines each hardware-AA pass can write, which is its scissor. Must equal aa_load_pass in
/// c/wiigx.c; tools/test_cull_m26.py checks that the two agree.
pub const AA_PASS_ROWS: [(u32, u32); 2] = [(0, 242), (238, 480)];
/// Lines of margin beyond the scissor before a draw counts as outside a pass. Far more than a sample offset,
/// a 1-pixel GX line, GX's vertex rounding or the copy filter's neighbouring line can need.
pub const AA_CULL_PAD: f64 = 8.0;
/// Above this size a transform's terms lose too much float precision to reason about, so the draw is kept.
const AA_CULL_MAX_TERM: f64 = 100_000.0;

/// Object-space [min x, min y, max x, max y] of vertices, or None if any coordinate is not finite. Every vertex
/// counts, including ones no index uses, so the box can only be too large.
pub fn object_bounds(v: &[GxVertex]) -> Option<[f32; 4]> {
    let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for q in v {
        if !q.x.is_finite() || !q.y.is_finite() { return None; }
        b = [b[0].min(q.x), b[1].min(q.y), b[2].max(q.x), b[3].max(q.y)];
    }
    if v.is_empty() { None } else { Some(b) }
}
/// Screen y range of an object-space box under an affine matrix, or None when it cannot be trusted.
pub fn screen_y_range(m: &[f32; 6], b: &[f32; 4]) -> Option<(f64, f64)> {
    let (a, c, t) = (m[1] as f64, m[3] as f64, m[5] as f64);
    let (x0, y0, x1, y1) = (b[0] as f64, b[1] as f64, b[2] as f64, b[3] as f64);
    let (ax0, ax1, cy0, cy1) = (a * x0, a * x1, c * y0, c * y1);
    for v in [ax0, ax1, cy0, cy1, t] {
        if !v.is_finite() || v.abs() > AA_CULL_MAX_TERM { return None; }
    }
    Some((ax0.min(ax1) + cy0.min(cy1) + t, ax0.max(ax1) + cy0.max(cy1) + t))
}
/// True only if nothing between y0 and y1, widened by `pad` lines, reaches the rows.
pub fn outside_rows(y0: f64, y1: f64, rows: (u32, u32), pad: f64) -> bool {
    y1 + pad < rows.0 as f64 || y0 - pad > rows.1 as f64
}

pub trait GxDevice {
    /// Embedded framebuffer size in pixels (Ruffle's viewport).
    fn dims(&self) -> (u32, u32);
    fn pixel_scale_x(&self)->f32 {1.0}
    /// Mission 23: leftmost logical x inside the frame.
    fn view_left(&self)->f32 {0.0}
    fn display_frame(&self)->Option<DisplayFrame> {None}
    /// Between frames only. Returns false, with nothing changed, if the device refuses.
    fn set_display_frame(&mut self,_frame:Option<DisplayFrame>)->bool {false}
    /// Make CPU writes to `buf` visible to the GPU (DCFlushRange on Wii).
    fn flush(&mut self, buf: &AlignedBuf);
    /// Start a frame: clear colour and depth "stencil" level 0.
    /// Mission 25: hardware anti-aliasing, between frames only. Returns whether the state now matches.
    fn set_hardware_aa(&mut self,on:bool)->bool {!on}
    /// Mission 30: the copy filter preset, between frames only. Returns whether the state now matches.
    fn set_aa_preset(&mut self,preset:u8)->bool {preset==0}
    /// How many times one frame must be drawn: 1, or 2 with hardware anti-aliasing.
    fn frame_passes(&self)->u32 {1}
    /// Finishes the current pass and starts the next one with the same clear colour.
    fn next_pass(&mut self,_clear:[u8;4]) {}
    /// Mission 26, PC test only: samples this draw would touch inside the current pass, without writing any.
    fn audit_draw(&mut self,_p:&DrawParams,_v:Verts<'_>)->u64 {0}
    fn begin_frame(&mut self, clear: [u8; 4]);
    fn draw(&mut self, p: &DrawParams, v: Verts<'_>);
    /// Mission 146 (G): `draw` of an indexed draw whose indices are also in the display list `list` (first `bytes`
    /// bytes, built by `dl::build` for `p.prim` and these indices, flushed with `dl_flush`). Default: `draw`.
    fn draw_dl(&mut self, p: &DrawParams, v: Verts<'_>, _list: &AlignedBuf, _bytes: u32) { self.draw(p, v) }
    /// Mission 146 (G): true when `draw_dl` really calls lists (Wii GX).
    fn dl_supported(&self) -> bool { false }
    /// Mission 146 (G): make a written list visible to the GPU (data cache flush only).
    fn dl_flush(&mut self, _list: &AlignedBuf, _bytes: u32) {}
    /// Finish: wait for the GPU, copy to the display, present.
    fn end_frame(&mut self);
    /// Mission 60: largest render-to-texture region (0, 0 = not supported). Both are multiples of 4.
    fn rtt_max(&self) -> (u32, u32) { (0, 0) }
    /// Mission 60: between frames only. True if draws (in cache pixel coordinates) now go to the cleared region
    /// x0, y0, w x h of a cache (x0, y0 multiples of 4; clear: premultiplied RGBA).
    fn rtt_begin(&mut self, _x0: u32, _y0: u32, _w: u32, _h: u32, _clear: [u8; 4]) -> bool { false }
    /// Mission 60: copies the region into its place in `dst`, the tex_w x tex_h cache texture, as GX RGBA8 texels
    /// (premultiplied), waits until they are in memory, and returns draws to the frame.
    #[allow(clippy::too_many_arguments)]
    fn rtt_end(&mut self, _dst: &mut AlignedBuf, _tex_w: u32, _tex_h: u32, _x0: u32, _y0: u32, _w: u32, _h: u32) {}
    /// Mission 60: [completed renders, refused begins] as the device counts them.
    fn rtt_counts(&self) -> [u32; 2] { [0, 0] }
    /// Mission 144 (I1): copies the frame drawn so far as the destination read by the following Difference draws.
    /// false = not possible here (hardware AA, render-to-texture, no memory): the caller draws them as Normal.
    /// Devices that read their destination directly (soft) need nothing.
    fn m144_diff_backdrop(&mut self) -> bool { true }
    /// Mission 144 (I1): frees the backdrop buffer (no Difference for a while, or memory pressure). Bytes freed.
    fn m144_diff_release(&mut self) -> usize { 0 }
    /// Mission 144 (I1): [backdrops copied, refused, Difference draws, buffer bytes].
    fn m144_diff_counts(&self) -> [u32; 4] { [0; 4] }
    /// Mission 110: true while the last frame may still be drawn by the GPU (end_frame left it in flight).
    /// Mission 118: Stage3D frame on the GPU (s3dgx.rs). begin: the frame's matrix (back-buffer pixels -> logical) and
    /// back-buffer size; clear / draw in order; end restores what the 2D renderer expects (depth = mask level 0).
    fn s3d_begin(&mut self, _m: &[f32; 6], _w: u32, _h: u32) {}
    fn s3d_clear(&mut self, _rgba: [u8; 4], _color: bool, _depth: Option<f32>) {}
    fn s3d_draw(&mut self, _p: &crate::s3dgx::P3d, _v: &[crate::s3dgx::V3d]) {}
    fn s3d_end(&mut self) {}
    fn gpu_busy(&self) -> bool { false }
    /// Mission 110: wait until no frame is in flight (its display copy done and shown). No-op when none is.
    fn sync_gpu(&mut self) {}
}

/// Mission 21: why the Wii device layer would refuse a draw. Same rules, same order, as `valid_params`,
/// `wgx_draw_indexed` and `wgx_draw_direct` in c/wiigx.c, and the same numbering as `wgx_reject_counts`.
pub const REJECT_NAMES: [&str; 9] = ["bad primitive or z mode", "non-finite position matrix", "non-finite texture matrix",
    "misaligned texture", "texture size over 1024 or zero", "too many or misaligned vertices", "index count not a whole primitive",
    "index out of range", "non-finite vertex"];
pub fn reject_reason(p: &DrawParams, v: &Verts<'_>) -> Option<usize> {
    if p.prim > 2 || p.zmode > 2 { return Some(0); }
    if !p.m.iter().all(|x| x.is_finite()) { return Some(1); }
    if !p.tex.is_null() {
        if !p.tm.iter().all(|x| x.is_finite()) { return Some(2); }
        if (p.tex as usize) & 31 != 0 { return Some(3); }
        if p.tex_w == 0 || p.tex_w > 1024 || p.tex_h == 0 || p.tex_h > 1024 { return Some(4); }
    }
    let whole = |n: usize| !((p.prim == prim::TRIANGLES && n % 3 != 0) || (p.prim == prim::LINES && n % 2 != 0));
    match v {
        Verts::Indexed { buf, count, idx, uni } => {
            if *count > 65536 || (buf.as_ptr() as usize) & 31 != 0 { return Some(5); }
            if buf.len() < indexed_bytes(*count, uni.is_some()) { return Some(5); } // Mission 144 (F2)
            if !whole(idx.len()) { return Some(6); }
            if idx.iter().any(|&i| i as usize >= *count) { return Some(7); }
        }
        Verts::Direct(d) => {
            if d.is_empty() { return None; }
            if d.len() > 65535 { return Some(5); }
            if !whole(d.len()) { return Some(6); }
            if d.iter().any(|v| !v.x.is_finite() || !v.y.is_finite()) { return Some(8); }
        }
    }
    None
}

#[cfg(test)]
mod cull_tests {
    use super::*;
    fn v(x: f32, y: f32) -> GxVertex { GxVertex { x, y, rgba: [0; 4] } }
    #[test]
    fn bounds_refuse_what_they_cannot_know() {
        assert_eq!(object_bounds(&[]), None);
        assert_eq!(object_bounds(&[v(0., 0.), v(f32::NAN, 1.)]), None);
        assert_eq!(object_bounds(&[v(0., f32::INFINITY)]), None);
        assert_eq!(object_bounds(&[v(1., 2.), v(-3., 5.)]), Some([-3., 2., 1., 5.]));
    }
    #[test]
    fn range_holds_every_vertex_under_any_matrix() {
        let (mut a, mut next) = (0x1234_5678u32, move |s: &mut u32| { *s ^= *s << 13; *s ^= *s >> 17; *s ^= *s << 5; (*s % 2000) as f32 / 10.0 - 100.0 });
        for _ in 0..20000 {
            let pts: Vec<GxVertex> = (0..5).map(|_| { let x = next(&mut a); let y = next(&mut a); v(x, y) }).collect();
            let m = [0.0, next(&mut a) / 40.0, 0.0, next(&mut a) / 40.0, 0.0, next(&mut a) * 4.0];
            let (y0, y1) = screen_y_range(&m, &object_bounds(&pts).unwrap()).unwrap();
            for q in &pts {
                let y = m[1] as f64 * q.x as f64 + m[3] as f64 * q.y as f64 + m[5] as f64;
                assert!(y >= y0 - 1e-9 && y <= y1 + 1e-9, "{y} {y0} {y1}");
            }
        }
    }
    #[test]
    fn untrustworthy_transforms_give_no_range() {
        let b = [0., 0., 1., 1.];
        assert!(screen_y_range(&[1., 0., 0., 1., 0., f32::NAN], &b).is_none());
        assert!(screen_y_range(&[1., f32::INFINITY, 0., 1., 0., 0.], &b).is_none());
        assert!(screen_y_range(&[1., 0., 0., 1., 0., 2e5], &b).is_none());
        assert!(screen_y_range(&[1., 0., 0., 2e5, 0., 0.], &b).is_none());
        assert!(screen_y_range(&[1., 0., 0., 1., 0., 5e4], &b).is_some());
    }
    #[test]
    fn outside_is_strict_at_the_margin() {
        let [top, bottom] = AA_PASS_ROWS;
        assert!(outside_rows(251., 300., top, AA_CULL_PAD));
        assert!(!outside_rows(250., 300., top, AA_CULL_PAD));
        assert!(!outside_rows(0., 1., top, AA_CULL_PAD));
        assert!(outside_rows(-50., -9., top, AA_CULL_PAD));
        assert!(!outside_rows(-50., -8., top, AA_CULL_PAD));
        assert!(outside_rows(0., 229., bottom, AA_CULL_PAD));
        assert!(!outside_rows(0., 230., bottom, AA_CULL_PAD));
        assert!(outside_rows(489., 500., bottom, AA_CULL_PAD));
        assert!(!outside_rows(488., 500., bottom, AA_CULL_PAD));
        // The join itself can never be outside either pass.
        for pass in AA_PASS_ROWS { assert!(!outside_rows(239., 241., pass, AA_CULL_PAD)); }
    }
}

pub fn verts_as_bytes(v: &[GxVertex]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}
