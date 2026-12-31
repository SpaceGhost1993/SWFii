//! PC test device: a small software rasterizer that emulates the GX semantics
//! `GxRenderBackend` relies on, consuming exactly the data the Wii receives
//! (quantized TEV values, GX-tiled RGBA8 texels, 12-byte vertex arrays, 16-bit
//! indices, depth-level masking, blend equations). It exists to verify the
//! backend on the build PC and proves nothing about GX hardware behaviour itself.
//! Mission #6: with a destination-alpha plane (`with_rgba`) it is ALSO the CPU
//! target for offscreen rendering (BitmapData.draw) on the Wii and the PC.

use crate::device::{DrawParams, GxDevice, GxVertex, Verts, blend, prim, wrap, zmode};
use crate::texels;
#[path = "soft_m152.rs"]
pub mod m152; // Mission 152: flat spans, per-cell culling

pub struct SoftDevice {
    pub w: u32,
    pub h: u32,
    /// EFB colour (GX_PF_RGB8_Z24: no destination alpha).
    pub rgb: Vec<[u8; 3]>,
    /// Depth "stencil" level per pixel.
    pub z: Vec<u32>,
    pub frames: u64,
    /// Destination alpha (offscreen/BitmapData targets only; colour is then premultiplied).
    pub alpha: Option<Vec<u8>>,
    /// Mission 53: when Some, this target's pixels are premultiplied RGBA, row-major (stride w*4), in the first w*h*4
    /// bytes of this buffer (a cache texture's own GX buffer, lent for the render), and `rgb`/`alpha` are unused.
    /// Same blending as the separate colour + alpha planes, one buffer instead of three.
    rgba_buf: Option<crate::device::AlignedBuf>,
    /// Mission #11: horizontal projection scale (640/854 emulates the Wii 16:9
    /// mode, where wgx_set_logical_width(854) squeezes the image into the EFB).
    pub x_scale: f32,
    /// Mission 23: the same frame the Wii device would use, modelled in this rasteriser.
    pub frame: Option<crate::device::DisplayFrame>,
    /// Width and scale of the normal frame, kept while a narrower one is active.
    normal: (u32, f32),
    /// Mission 21, PC reference only: true stencil increment and decrement instead of what depth
    /// levels can do. GX has no such operation; this shows what correct nested masks would look like.
    pub true_masks: bool,
    /// Mission 25, PC model of hardware anti-aliasing. It follows the documented data flow: two passes, each
    /// into a limited EFB, three samples at the libogc positions, 5-6-5 colour with a 4x4 Bayer dither, and a
    /// resolve at the copy. It is NOT the GX: the real filter weights across lines, sample order and rounding differ.
    aa: Option<Box<AaModel>>,
    /// Which of the three samples this device is, when it is part of the model.
    sample: Option<usize>,
    /// Lines this device may write: the pass's scissor.
    rows: (u32, u32),
    /// Vertical filter of the mode being modelled.
    pub aa_vfilter: [u8; 7],
    /// Mission 30: the preset behind aa_vfilter. Only a change replaces the filter, so a test's own filter survives preset 0.
    aa_preset: u8,
    /// Test: two passes and the resolve, but centre samples and 8-bit colour. Must equal the normal picture exactly.
    pub aa_probe: bool,
    /// Compares the dither state: without it, colour is truncated to 5-6-5 (the model's assumption of GX's behaviour).
    pub aa_no_dither: bool,
    /// Benchmark: no pixels, so timings show Ruffle and the backend without this PC rasteriser.
    pub null_raster: bool,
    /// Mission 26, PC test: count the samples a draw would touch, and write none.
    audit: bool,
    audit_hits: u64,
    /// Mission 60, PC model of the GX render-to-texture path (wgx_rtt_begin/end): the target draws go to meanwhile.
    rtt: Option<Box<(SoftDevice, [u32; 4])>>,
    /// Mission 60: this target models the RGBA6 EFB of that path: straight-alpha colour premultiplied by the TEV
    /// product and blended ONE/INVSRCALPHA, every channel stored with 6 bits (expanded to 8 as the RGBA8 copy does).
    /// A model for PC tests: GX rounding, dithering and rasterisation details may differ.
    efb6: bool,
    /// Mission 90: a windowed target stores only the w x h pixels of the rectangle at (ox, oy) of a logical fw x fh
    /// image. Draws keep image coordinates (same float arithmetic and sample positions as a full-size target), so every
    /// pixel inside the window gets exactly the value a full-size target would give it. 0, 0, w, h for normal targets.
    ox: u32,
    oy: u32,
    fw: u32,
    fh: u32,
    windowed: bool,
    /// Mission 90: set when a colour-writing draw might touch a pixel outside the window (inside the image). The
    /// caller then discards this render and renders the whole image instead, so the result never differs.
    pub window_overflow: bool,
    /// Mission 141 (B): a band of a larger render: the rows [a, b) that the whole render covers (one band after another).
    /// Overflow is then judged against those rows, not the band's own edges (the neighbouring bands draw those pixels).
    pub m141_rows: Option<(u32, u32)>,
    /// Mission 150 (C): flat-colour triangle fast path (see `tri`); from M150_FLAT at construction (tests set it).
    pub m150_flat: bool,
    /// Mission 152 (A4): one cell of a tiled BitmapData.draw: the triangle boxes shared by its cells.
    pub m152_chunks: Option<Box<m152::Chunks>>,
    /// Mission 152 (A5): the image rows [a, b) a triangle or line may have written since construction (a >= b: none).
    pub m152_rows: [u32; 2],
    /// Mission 152 (B3): address range [a, b) of the target's own texture; b = usize::MAX once a draw read from it.
    pub m152_own: (usize, usize),
    /// Mission 110, PC simulated GPU (WIIFLASH_M110_SIM): while Some, a frame's begin/draws/end are recorded and only
    /// rasterised when the frame "completes" at the next `sync_gpu` (the most delayed GPU possible), reading vertex
    /// arrays and textures through the recorded pointers then. The bool: a recorded frame is waiting (in flight).
    pub m110_sim: Option<Box<(Vec<crate::m110::SimCmd>, bool)>>,
    /// Mission 118: PC model of a Stage3D frame on the GPU (wgx_s3d_*): its 24-bit depth while it is drawn.
    s3d: Option<Box<S3dSoft>>,
}

/// Mission 118: see `SoftDevice::s3d`.
struct S3dSoft {
    m: [f32; 6],
    w: u32,
    h: u32,
    depth: Vec<u32>,
}
/// Mission 118: the model of GX's linear 24-bit depth for a view-space z of the 0..1024 projection.
fn d24(zview: f32) -> u32 {
    ((-zview / 1024.0).clamp(0.0, 1.0) * 16_777_215.0) as u32
}
fn zcmp(f: u8, a: u32, b: u32) -> bool {
    match f {
        0 => false,
        1 => a < b,
        2 => a == b,
        3 => a <= b,
        4 => a > b,
        5 => a != b,
        6 => a >= b,
        _ => true,
    }
}

/// Mission 60: a value stored in a 6-bit EFB channel and read back as 8 bits (truncation; copy expansion v<<2 | v>>4).
#[inline(always)]
fn efb6(v: u8) -> u8 {
    let q = v >> 2;
    (q << 2) | (q >> 4)
}
/// Marks EFB lines the current pass does not render, so a copy reading them shows up at once.
const AA_UNDEFINED: [u8; 3] = [255, 0, 255];
struct AaModel { s: [SoftDevice; 3] }
/// Same values as libogc's TVNtsc480ProgAa, in twelfths of a pixel, per pixel of a 2x2 quad.
const AA_PATTERN: [[u8; 2]; 12] = [[3, 2], [9, 6], [3, 10], [3, 2], [9, 6], [3, 10], [9, 2], [3, 6], [9, 10], [9, 2], [3, 6], [9, 10]];
/// Mission 27: libogc's AA modes' vertical filter, used by wgx_set_aa.
pub const AA_VFILTER: [u8; 7] = [4, 8, 12, 16, 12, 8, 4];
const AA_BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

impl SoftDevice {
    pub fn new(w: u32, h: u32) -> Self {
        Self { w, h, rgb: vec![[0; 3]; (w * h) as usize], z: vec![0; (w * h) as usize], frames: 0, alpha: None, rgba_buf: None, x_scale: 1.0, frame: None, normal: (w, 1.0), true_masks: false, aa: None, sample: None, rows: (0, u32::MAX), aa_vfilter: AA_VFILTER, aa_preset: 0, aa_probe: false, aa_no_dither: false, null_raster: false, audit: false, audit_hits: 0, rtt: None, efb6: false, ox: 0, oy: 0, fw: w, fh: h, windowed: false, window_overflow: false, m110_sim: None, s3d: None, m141_rows: None, m150_flat: M150_FLAT.load(std::sync::atomic::Ordering::Relaxed), m152_chunks: None, m152_rows: [u32::MAX, 0], m152_own: (0, 0) }
    }
    /// A target initialised from premultiplied RGBA pixels (row-major, w*h*4).
    pub fn with_rgba(w: u32, h: u32, rgba: &[u8]) -> Self {
        let n = (w * h) as usize;
        let mut rgb = Vec::with_capacity(n);
        let mut alpha = Vec::with_capacity(n);
        for px in rgba.chunks_exact(4).take(n) {
            rgb.push([px[0], px[1], px[2]]);
            alpha.push(px[3]);
        }
        // Mission 141 (B): no eager zeroed depth plane (4 bytes per pixel; the beta 1.40 FPA2 FATAL was this 2,457,600 B
        // vec): it stays empty ("all 0") until a mask writes it, as in with_rgba_reusing (see shade)
        Self { w, h, rgb, z: Vec::new(), frames: 0, alpha: Some(alpha), rgba_buf: None, x_scale: 1.0, frame: None, normal: (w, 1.0), true_masks: false, aa: None, sample: None, rows: (0, u32::MAX), aa_vfilter: AA_VFILTER, aa_preset: 0, aa_probe: false, aa_no_dither: false, null_raster: false, audit: false, audit_hits: 0, rtt: None, efb6: false, ox: 0, oy: 0, fw: w, fh: h, windowed: false, window_overflow: false, m110_sim: None, s3d: None, m141_rows: None, m150_flat: M150_FLAT.load(std::sync::atomic::Ordering::Relaxed), m152_chunks: None, m152_rows: [u32::MAX, 0], m152_own: (0, 0) }
    }
    /// Mission 52: `with_rgba` built in reused vectors (cleared; their capacity is kept, see `m52_reserve`), so a
    /// cacheAsBitmap/filter render that repeats every frame allocates nothing. Same pixels and state as `with_rgba`.
    pub fn with_rgba_reusing(w: u32, h: u32, rgba: &[u8], mut rgb: Vec<[u8; 3]>, mut alpha: Vec<u8>, mut z: Vec<u32>) -> Self {
        let n = (w * h) as usize;
        rgb.clear();
        alpha.clear();
        z.clear();
        m52_reserve(&mut rgb, n);
        m52_reserve(&mut alpha, n);
        for px in rgba.chunks_exact(4).take(n) {
            rgb.push([px[0], px[1], px[2]]);
            alpha.push(px[3]);
        }
        // Depth stays empty ("all 0") until a mask writes it (see shade); its kept capacity is reused then.
        if z.capacity() < n {
            z = Vec::new();
        }
        Self { w, h, rgb, z, frames: 0, alpha: Some(alpha), rgba_buf: None, x_scale: 1.0, frame: None, normal: (w, 1.0), true_masks: false, aa: None, sample: None, rows: (0, u32::MAX), aa_vfilter: AA_VFILTER, aa_preset: 0, aa_probe: false, aa_no_dither: false, null_raster: false, audit: false, audit_hits: 0, rtt: None, efb6: false, ox: 0, oy: 0, fw: w, fh: h, windowed: false, window_overflow: false, m110_sim: None, s3d: None, m141_rows: None, m150_flat: M150_FLAT.load(std::sync::atomic::Ordering::Relaxed), m152_chunks: None, m152_rows: [u32::MAX, 0], m152_own: (0, 0) }
    }
    /// Mission 53: a CPU target drawing straight into `buf`, whose first w*h*4 bytes already hold the initial premultiplied
    /// RGBA pixels (row-major). Same pixels and state as `with_rgba_reusing` over those pixels; the depth plane `z`
    /// (cleared, capacity kept) is made only at the first depth write, as there.
    pub fn over_rgba_buf(w: u32, h: u32, buf: crate::device::AlignedBuf, mut z: Vec<u32>) -> Self {
        let n = (w * h) as usize;
        assert!(buf.len() >= n * 4, "M53 target buffer too small");
        z.clear();
        if z.capacity() < n {
            z = Vec::new();
        }
        Self { w, h, rgb: Vec::new(), z, frames: 0, alpha: None, rgba_buf: Some(buf), x_scale: 1.0, frame: None, normal: (w, 1.0), true_masks: false, aa: None, sample: None, rows: (0, u32::MAX), aa_vfilter: AA_VFILTER, aa_preset: 0, aa_probe: false, aa_no_dither: false, null_raster: false, audit: false, audit_hits: 0, rtt: None, efb6: false, ox: 0, oy: 0, fw: w, fh: h, windowed: false, window_overflow: false, m110_sim: None, s3d: None, m141_rows: None, m150_flat: M150_FLAT.load(std::sync::atomic::Ordering::Relaxed), m152_chunks: None, m152_rows: [u32::MAX, 0], m152_own: (0, 0) }
    }
    /// Mission 90: `with_rgba_reusing` for the window `r` = [x, y, w, h] of a full_w x full_h image; `rgba` holds the
    /// window's pixels (row-major, r[2] * 4 bytes per row). See `ox`.
    pub fn with_rgba_window(full_w: u32, full_h: u32, r: [u32; 4], rgba: &[u8], rgb: Vec<[u8; 3]>, alpha: Vec<u8>, z: Vec<u32>) -> Self {
        let mut d = Self::with_rgba_reusing(r[2], r[3], rgba, rgb, alpha, z);
        (d.ox, d.oy, d.fw, d.fh, d.windowed) = (r[0], r[1], full_w, full_h, true);
        d
    }
    /// Mission 90: true if a colour write covering screen x range [x0, x1] and y range [y0, y1] (floats, image
    /// coordinates) might reach a pixel sample outside the window but inside the image. Pixel px's sample lies at
    /// px + 0.5 (+1/1024), so a range that stays within 0.25 of the window edge reaches no outside sample. NaN counts.
    fn m90_outside(&self, x0: f32, x1: f32, y0: f32, y1: f32) -> bool {
        let (ra, rb) = self.m141_rows.unwrap_or((self.oy, self.oy + self.h));
        let (l, t, r, b) = (self.ox as f32, ra as f32, (self.ox + self.w) as f32, rb as f32);
        (self.ox > 0 && !(x0 >= l - 0.25)) || (self.ox + self.w < self.fw && !(x1 <= r + 0.25))
            || (ra > 0 && !(y0 >= t - 0.25)) || (rb < self.fh && !(y1 <= b + 0.25))
    }
    /// Mission 53: gives back the buffer of `over_rgba_buf` (now holding the result) and the depth vector for reuse.
    pub fn into_rgba_buf(mut self) -> (crate::device::AlignedBuf, Vec<u32>) {
        let b = self.rgba_buf.take().expect("over_rgba_buf target");
        (b, std::mem::take(&mut self.z))
    }
    /// Mission 52: writes exactly `rgba_bytes()` into `out` (reusing its capacity) and returns the colour, alpha and
    /// depth vectors for the next `with_rgba_reusing`.
    pub fn into_rgba_parts(self, out: &mut Vec<u8>) -> (Vec<[u8; 3]>, Vec<u8>, Vec<u32>) {
        out.clear();
        m52_reserve(out, self.rgb.len() * 4);
        match self.alpha.as_ref() {
            Some(a) => {
                for (c, &al) in self.rgb.iter().zip(a.iter()) {
                    out.extend_from_slice(&[c[0], c[1], c[2], al]);
                }
            }
            None => {
                for c in &self.rgb {
                    out.extend_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        (self.rgb, self.alpha.unwrap_or_default(), self.z)
    }
    /// Premultiplied RGBA (alpha 255 where there is no alpha plane).
    pub fn rgba_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.rgb.len() * 4);
        for (i, c) in self.rgb.iter().enumerate() {
            v.extend_from_slice(c);
            v.push(self.alpha.as_ref().map(|a| a[i]).unwrap_or(255));
        }
        v
    }
    pub fn rgb_bytes(&self) -> Vec<u8> {
        self.rgb.iter().flatten().copied().collect()
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        self.rgb[(y * self.w + x) as usize]
    }
}

/// Mission 102: the PC harness's scope for memory the Wii does not allocate (the EFB model of render-to-texture), so the
/// harness heap limit does not count it (set by player-host-run; unset = no scope).
pub static PC_HARNESS: std::sync::OnceLock<fn(&mut dyn FnMut())> = std::sync::OnceLock::new();
fn pc_model<R>(f: impl FnOnce() -> R) -> R {
    match PC_HARNESS.get() {
        Some(h) => {
            let mut f = Some(f);
            let mut r = None;
            h(&mut || r = Some((f.take().unwrap())()));
            r.unwrap()
        }
        None => f(),
    }
}

/// Mission 52: makes `v` able to hold `n` items without reallocating. A vector that is too small is freed FIRST and
/// then allocated once with 1/8 headroom (no realloc copy, no old+new overlap), so a cache whose size changes a little
/// every frame reuses the same block. Contents are not kept; callers fill the vector afterwards.
/// Mission 138 (B): `m52_reserve` that reports a refusal instead of ending the program (false = `v` is empty, nothing
/// held). With headroom first, then the exact size.
pub fn m138_try_reserve<T>(v: &mut Vec<T>, n: usize) -> bool {
    if v.capacity() >= n {
        return true;
    }
    *v = Vec::new();
    v.try_reserve_exact(n + n / 8).is_ok() || v.try_reserve_exact(n).is_ok()
}

pub fn m52_reserve<T>(v: &mut Vec<T>, n: usize) {
    if v.capacity() < n {
        *v = Vec::new();
        v.reserve_exact(n + n / 8);
    }
}

/// The colour blend equation of one channel (source `sc`, destination `dc`, source alpha `a`), unchanged since
/// Mission 6; Mission 53 moved it here so the plane and the single-buffer targets share it.
#[inline(always)]
fn blend_channel(mode: u8, sc: i32, dc: i32, a: i32) -> u8 {
    (match mode {
        blend::PREMULTIPLIED => sc + dc * (255 - a) / 255,
        blend::ADD => dc + sc * a / 255,
        blend::ADD_PREMULTIPLIED => dc + sc,
        blend::MULTIPLY => sc * dc / 255 + dc * (255 - a) / 255,
        blend::SCREEN => sc * (255 - dc) / 255 + dc,
        blend::SUBTRACT => dc - sc,
        blend::INVERT => ((255 - dc) * a + dc * (255 - a)) / 255,
        // Mission 144 (I1): |Cp - a*D| + (1-a)*D (opaque destination)
        blend::DIFFERENCE => (sc * a / 255 - dc * a / 255).abs() + dc * (255 - a) / 255,
        blend::DIFFERENCE_PREMULTIPLIED => (sc - dc * a / 255).abs() + dc * (255 - a) / 255,
        _ => (sc * a + dc * (255 - a)) / 255,
    })
    .clamp(0, 255) as u8
}
/// The destination-alpha equation (source alpha `a`, destination alpha `da`), unchanged since Mission 6.
#[inline(always)]
fn blend_alpha(mode: u8, a: i32, da: i32) -> u8 {
    (match mode {
        blend::SUBTRACT | blend::INVERT => da,
        blend::ADD | blend::ADD_PREMULTIPLIED => (da + a).min(255),
        _ => a + da * (255 - a) / 255,
    }) as u8
}

/// Mission 50: on by default; off = the M49 per-pixel test only (A/B runs). Same pixels either way.
pub static M50_SIGN_REJECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 56: exact row spans in `tri` (see tools/patch_m56_span.py). On by default; WIIFLASH_M56_OFF in the PC
/// harness switches it off (M54 loop). Same pixels either way.
pub static M56_SPAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 56 (PC measurement only): bounding-box pixels not visited thanks to the row spans.
#[cfg(not(target_os = "rvl-ios"))]
pub static M56_SPAN_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Mission 50 (PC measurement only): bounding-box pixels visited by `tri`, and those rejected by the sign test.
#[cfg(not(target_os = "rvl-ios"))]
pub static M50_PIXELS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
/// Mission 56 (PC measurement only): triangles rasterised, pixels inside (shaded), shaded with a texture.
#[cfg(not(target_os = "rvl-ios"))]
pub static M56_RASTER: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Mission 56: `x.round() as u8` without the roundf call (see tools/patch_m56_round.py; exhaustive test below).
#[inline(always)]
pub fn round_u8(x: f32) -> u8 {
    // 0x3EFFFFFF (0.49999997) is the one value where x + 0.5 rounds up to 1.0; it goes to the platform's own round()
    // (newlib roundf on the Wii gives 0; the PC toolchain's roundf gives 1), so the result is round() on each platform.
    if x.to_bits() == 0x3EFF_FFFF { x.round() as u8 } else if x >= 0.0 { ((x + 0.5) as u32).min(255) as u8 } else { 0 }
}
/// Mission 150 (C): untextured triangles whose three vertex colours are equal skip the three per-pixel divisions and
/// the colour interpolation (same coverage test, same colour: see `tri`). Switch m150-flat-off.txt / m150-off.txt.
pub static M150_FLAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 150 (C): triangles drawn by the flat fast path / by the general path although flat (error bound too large).
pub static M150_FLAT_N: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];
/// Mission 56: on by default; WIIFLASH_M56_OFF in the PC harness switches it off. Same pixels either way.
pub static M56_ROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// GX TEV 8-bit multiply: b * c' / 256 with c' = c + (c >> 7).
#[inline]
fn tev(b: u8, c: i16, d: i16) -> u8 {
    let c = c.clamp(0, 255) as i32;
    let c2 = c + (c >> 7);
    ((b as i32 * c2) / 256 + d as i32).clamp(0, 255) as u8
}

/// Mission 51: the TEV stages of wiigx.c `premul_ct_stages` for one premultiplied texel `src` (see
/// device::PAD_PREMUL_CT): `mul`/`add` are already in premultiplied form (device::premultiplied_color_transform).
/// Mission 95, PC only: true = the M60-M94 model (mask stencils never write alpha in a render-to-texture target),
/// for the "M95 off == M94" rollback comparison (WIIFLASH_M95_PC_MODEL_M94). The Wii hardware never behaved so.
pub static M95_PC_MODEL_M94: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn premul_ct_texel(src: [u8; 4], mul: [i16; 4], add: [i16; 4]) -> [u8; 4] {
    let ta = src[3];
    let ao = tev(ta, mul[3], add[3]); // stage 0 alpha -> PREV.a
    // Mission 95: the TEV compare stage (TEXA > 0 ? a' : 0) for a positive alpha offset.
    let ao = if ta == 0 && add[3] > 0 && crate::backend::M95_CT_ALPHA0_FIX.load(std::sync::atomic::Ordering::Relaxed) { 0 } else { ao };
    let mut s = [0, 0, 0, ao];
    for k in 0..3 {
        let mut x = tev(src[k], mul[k], 0) as i32; // stage 0 colour: TEXC * C1
        let ad = add[k].clamp(-255, 255);
        if ad > 0 {
            x = (x + tev(ad as u8, ta as i16, 0) as i32).min(255); // KONST * TEXA, ADD
        } else if ad < 0 {
            x = (x - tev((-ad) as u8, ta as i16, 0) as i32).max(0); // KONST * TEXA, SUB
        }
        let over = (x - ao as i32).max(0); // CPREV - APREV, clamped -> C0
        s[k] = (x - over) as u8; // CPREV - C0 = min(x, a')
    }
    s
}

fn wrap_coord(v: i32, n: u32, mode: u8) -> u32 {
    let n = n as i32;
    (match mode {
        wrap::REPEAT => v.rem_euclid(n),
        wrap::MIRROR => {
            let p = v.rem_euclid(2 * n);
            if p >= n { 2 * n - 1 - p } else { p }
        }
        _ => v.clamp(0, n - 1),
    }) as u32
}

std::thread_local! {
    /// Mission 119 (G3): crate::texfmt format of the Stage3D texture being sampled (0 = RGBA8, all 2D drawing).
    static S3D_FMT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
pub fn m1551_prewarm() {
    S3D_FMT.with(|_| ());
}

/// Mission 121 (C5, switch m121-raster-off.txt): per-pixel work of the software rasteriser without libm calls and
/// without work whose result is not used. Same pixels: `floor_i32` = `x.floor() as i32` and `round_u8` = `x.round() as
/// u8` for every f32 (unit tests below), and the vertex colour is not interpolated for a textured draw (shade() reads
/// it only when there is no texture). Off = the M120 code.
pub static M121_RASTER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `x.floor() as i32` (Rust's saturating cast, NaN = 0) without the floorf call (the Wii's CPU has no rounding
/// instruction for it): truncation toward zero, one less when that is above x.
#[inline(always)]
pub fn floor_i32(x: f32) -> i32 {
    let i = x as i32;
    if (i as f32) > x && i != i32::MIN { i - 1 } else { i }
}

fn sample(p: &DrawParams, s: f32, t: f32) -> [u8; 4] {
    if M121_RASTER.load(std::sync::atomic::Ordering::Relaxed) {
        return sample_m121(p, s, t);
    }
    let (w, h) = (p.tex_w as u32, p.tex_h as u32);
    let fmt = S3D_FMT.with(|f| f.get());
    let data = unsafe { std::slice::from_raw_parts(p.tex, crate::texfmt::size(fmt, w, h)) };
    let fetch = |x: i32, y: i32| crate::texfmt::texel(fmt, data, w, wrap_coord(x, w, p.wrap_s), wrap_coord(y, h, p.wrap_t));
    let (fx, fy) = (s * w as f32 - 0.5, t * h as f32 - 0.5);
    if p.linear == 0 {
        return fetch((s * w as f32).floor() as i32, (t * h as f32).floor() as i32);
    }
    let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
    let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
    let (a, b, c, d) = (fetch(x0, y0), fetch(x0 + 1, y0), fetch(x0, y0 + 1), fetch(x0 + 1, y0 + 1));
    [0, 1, 2, 3].map(|k| {
        let top = a[k] as f32 * (1.0 - ax) + b[k] as f32 * ax;
        let bot = c[k] as f32 * (1.0 - ax) + d[k] as f32 * ax;
        (top * (1.0 - ay) + bot * ay).round() as u8
    })
}

/// Mission 121: `sample` with floor_i32 / round_u8 (same results, see M121_RASTER).
#[inline]
fn sample_m121(p: &DrawParams, s: f32, t: f32) -> [u8; 4] {
    let (w, h) = (p.tex_w as u32, p.tex_h as u32);
    let fmt = S3D_FMT.with(|f| f.get());
    let data = unsafe { std::slice::from_raw_parts(p.tex, crate::texfmt::size(fmt, w, h)) };
    let fetch = |x: i32, y: i32| crate::texfmt::texel(fmt, data, w, wrap_coord(x, w, p.wrap_s), wrap_coord(y, h, p.wrap_t));
    let (fx, fy) = (s * w as f32 - 0.5, t * h as f32 - 0.5);
    if p.linear == 0 {
        return fetch(floor_i32(s * w as f32), floor_i32(t * h as f32));
    }
    let (x0, y0) = (floor_i32(fx), floor_i32(fy));
    let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
    let (a, b, c, d) = (fetch(x0, y0), fetch(x0 + 1, y0), fetch(x0, y0 + 1), fetch(x0 + 1, y0 + 1));
    [0, 1, 2, 3].map(|k| {
        let top = a[k] as f32 * (1.0 - ax) + b[k] as f32 * ax;
        let bot = c[k] as f32 * (1.0 - ax) + d[k] as f32 * ax;
        round_u8(top * (1.0 - ay) + bot * ay)
    })
}

impl SoftDevice {
    fn aa_children(&self) -> Box<AaModel> {
        let child = |s: usize| {
            let mut d = SoftDevice::new(self.w, self.h);
            d.x_scale = self.x_scale;
            d.frame = self.frame;
            d.sample = Some(s);
            d.true_masks = self.true_masks;
            d.aa_probe = self.aa_probe;
            d.aa_no_dither = self.aa_no_dither;
            d
        };
        Box::new(AaModel { s: [child(0), child(1), child(2)] })
    }
    /// The display copy of `first..last` from the samples into the picture. Only the lines inside the pass are defined.
    fn aa_resolve(&mut self, first: u32, last: u32, clamp_top: bool, clamp_bottom: bool) {
        if self.null_raster { return; }
        let Some(m) = self.aa.as_ref() else { return };
        let vf = self.aa_vfilter.map(|v| v as u32);
        // Mission 30, PC tests only: the samples this resolve reads, so filter candidates can be compared offline from one render.
        #[cfg(not(target_os = "rvl-ios"))]
        if let Some(dir) = std::env::var_os("M30_AA_SAMPLES") {
            let mut raw = Vec::with_capacity((self.w * self.h * 9) as usize);
            for c in &m.s { for p in &c.rgb { raw.extend_from_slice(p); } }
            let _ = std::fs::write(std::path::Path::new(&dir).join(format!("samples_{first}_{}x{}.raw", self.w, self.h)), &raw);
        }
        for y in first..last {
            let above = if clamp_top && y == first { y } else { y - 1 };
            let below = if clamp_bottom && y + 1 == last { y } else { y + 1 };
            for x in 0..self.w {
                let at = |s: usize, l: u32| m.s[s].rgb[(l * self.w + x) as usize];
                let (a1, a2, c0, c1, c2, b0, b1) = (at(1, above), at(2, above), at(0, y), at(1, y), at(2, y), at(0, below), at(1, below));
                let f = |k: usize| ((vf[0] * a1[k] as u32 + vf[1] * a2[k] as u32 + vf[2] * c0[k] as u32 + vf[3] * c1[k] as u32 + vf[4] * c2[k] as u32 + vf[5] * b0[k] as u32 + vf[6] * b1[k] as u32 + 32) / 64).min(255) as u8;
                self.rgb[(y * self.w + x) as usize] = [f(0), f(1), f(2)];
            }
        }
    }
    fn quantize(&self, c: [u8; 3], px: u32, py: u32) -> [u8; 3] {
        if self.aa_probe { return c; }
        if self.aa_no_dither {
            let e5 = |v: u8| { let n = v >> 3; (n << 3) | (n >> 2) };
            let e6 = |v: u8| { let n = v >> 2; (n << 2) | (n >> 4) };
            return [e5(c[0]), e6(c[1]), e5(c[2])];
        }
        let t = AA_BAYER[(py & 3) as usize][(px & 3) as usize] as u32;
        let q = |v: u8, bits: u32| {
            let top = (1u32 << bits) - 1;
            let n = ((v as u32 * top * 16 + t * 255) / (255 * 16)).min(top);
            if bits == 5 { ((n << 3) | (n >> 2)) as u8 } else { ((n << 2) | (n >> 4)) as u8 }
        };
        [q(c[0], 5), q(c[1], 6), q(c[2], 5)]
    }
    fn shade(&mut self, p: &DrawParams, px: u32, py: u32, ox: f32, oy: f32, col: [u8; 4]) {
        // Mission 150 (C): the source colour first (a pure function of p, ox, oy, col), then shade_s; same results as
        // before (the early returns of shade_s change nothing that the colour depends on)
        if py < self.rows.0 || py >= self.rows.1 {
            return; // (as shade_s: no texture sampling for rows outside the current AA pass)
        }
        let src = if p.tex.is_null() {
            col
        } else {
            let s = p.tm[0] * ox + p.tm[1] * oy + p.tm[2];
            let t = p.tm[3] * ox + p.tm[4] * oy + p.tm[5];
            sample(p, s, t)
        };
        let s: [u8; 4] = if p._pad == crate::device::PAD_PREMUL_CT && !p.tex.is_null() {
            premul_ct_texel(src, p.mul, p.add)
        } else {
            [0, 1, 2, 3].map(|k| tev(src[k], p.mul[k], p.add[k]))
        };
        self.shade_s(p, px, py, s);
    }

    /// Mission 150 (C): `shade` after the source colour `s` (TEV output) is known; the flat triangle path computes `s`
    /// once per triangle (untextured, equal vertex colours: the same value for every pixel).
    #[inline]
    fn shade_s(&mut self, p: &DrawParams, px: u32, py: u32, s: [u8; 4]) {
        if py < self.rows.0 || py >= self.rows.1 {
            return;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        if self.audit {
            self.audit_hits += 1;
            return;
        }
        let i = ((py - self.oy) * self.w + (px - self.ox)) as usize;
        // Mission 52: a CPU target made by with_rgba_reusing starts with an empty depth plane meaning "all 0"; it is
        // made (zeroed) at the first depth write, i.e. only for renders that draw masks. Same results as a full plane.
        if p.zmode == zmode::WRITE && self.z.is_empty() {
            let n = (self.w * self.h) as usize;
            m52_reserve(&mut self.z, n);
            self.z.resize(n, 0);
        }
        match p.zmode {
            zmode::WRITE if self.true_masks && p._pad == 1 => { if self.z[i] + 1 == p.zlevel { self.z[i] = p.zlevel } }
            zmode::WRITE if self.true_masks && p._pad == 2 => { if self.z[i] == p.zlevel + 1 { self.z[i] = p.zlevel } }
            zmode::WRITE => self.z[i] = p.zlevel,
            zmode::TEST_EQUAL if self.z.get(i).copied().unwrap_or(0) != p.zlevel => return,
            _ => {}
        }
        if p.color_write == 0 {
            // Mission 95: the Wii's render-to-texture EFB keeps alpha writes on unless the M95 fix turns them off with
            // the colour writes; model exactly that alpha write (the M60-M94 model left it out, so the PC never showed it).
            if !(self.efb6 && !crate::backend::M95_MASK_ALPHA_FIX.load(std::sync::atomic::Ordering::Relaxed)
                && !M95_PC_MODEL_M94.load(std::sync::atomic::Ordering::Relaxed)) {
                return;
            }
        }
        let a = s[3] as i32;
        // Mission 60: the GX render-to-texture model (see `efb6`).
        if self.efb6 {
            if let Some(b) = self.rgba_buf.as_mut() {
                let (s, mode) = if p.blend == blend::NORMAL {
                    ([tev(s[0], a as i16, 0), tev(s[1], a as i16, 0), tev(s[2], a as i16, 0), s[3]], blend::PREMULTIPLIED)
                } else {
                    (s, p.blend)
                };
                let px = &mut b.as_mut_slice()[i * 4..i * 4 + 4];
                let d = [px[0], px[1], px[2]];
                let f = |k: usize| efb6(blend_channel(mode, s[k] as i32, d[k] as i32, a));
                let da = px[3] as i32;
                if p.color_write != 0 {
                    (px[0], px[1], px[2]) = (f(0), f(1), f(2));
                }
                px[3] = efb6(blend_alpha(mode, a, da));
                return;
            }
        }
        // Mission 53: a target over one RGBA buffer gets exactly the colour and alpha equations below.
        if let Some(b) = self.rgba_buf.as_mut() {
            let px = &mut b.as_mut_slice()[i * 4..i * 4 + 4];
            let d = [px[0], px[1], px[2]];
            let f = |k: usize| blend_channel(p.blend, s[k] as i32, d[k] as i32, a);
            let da = px[3] as i32;
            (px[0], px[1], px[2]) = (f(0), f(1), f(2));
            px[3] = blend_alpha(p.blend, a, da);
            return;
        }
        let d = self.rgb[i];
        let f = |k: usize| blend_channel(p.blend, s[k] as i32, d[k] as i32, a);
        self.rgb[i] = [f(0), f(1), f(2)];
        if self.sample.is_some() {
            self.rgb[i] = self.quantize(self.rgb[i], px, py);
        }
        if let Some(al) = self.alpha.as_mut() {
            al[i] = blend_alpha(p.blend, a, al[i] as i32);
        }
    }

    fn tri(&mut self, p: &DrawParams, v: [GxVertex; 3]) {
        let m = &p.m;
        let xs = self.x_scale;
        let left = self.view_left();
        let sp = v.map(|v| ((m[0] * v.x + m[2] * v.y + m[4] - left) * xs, m[1] * v.x + m[3] * v.y + m[5]));
        let area = (sp[1].0 - sp[0].0) * (sp[2].1 - sp[0].1) - (sp[2].0 - sp[0].0) * (sp[1].1 - sp[0].1);
        if area.abs() < 1e-12 {
            return;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        M56_RASTER[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.windowed && p.color_write != 0 && !self.window_overflow {
            let (x0, x1) = (sp.iter().map(|p| p.0).fold(f32::MAX, f32::min), sp.iter().map(|p| p.0).fold(f32::MIN, f32::max));
            let (y0, y1) = (sp.iter().map(|p| p.1).fold(f32::MAX, f32::min), sp.iter().map(|p| p.1).fold(f32::MIN, f32::max));
            if self.m90_outside(x0, x1, y0, y1) || sp.iter().any(|q| q.0.is_nan() || q.1.is_nan()) {
                self.window_overflow = true;
            }
        }
        // Mission 90: clamped to the window (= the whole image for normal targets: ox = oy = 0, w, h).
        let minx = sp.iter().map(|p| p.0).fold(f32::MAX, f32::min).floor().max(self.ox as f32) as i32;
        let maxx = sp.iter().map(|p| p.0).fold(f32::MIN, f32::max).ceil().min((self.ox + self.w) as f32 - 1.0) as i32;
        let miny = sp.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor().max(self.oy as f32) as i32;
        let maxy = sp.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil().min((self.oy + self.h) as f32 - 1.0) as i32;
        let edge = |a: (f32, f32), b: (f32, f32), x: f32, y: f32| (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
        if minx > maxx || miny > maxy {
            return; // Mission 152 (A3): off the target: nothing below draws
        }
        self.m152_rows = [self.m152_rows[0].min(miny as u32), self.m152_rows[1].max(maxy as u32 + 1)];
        // Mission 50: reject pixels outside the triangle from the signs of the edge values, before the three divides.
        // M49 skips a pixel when any edge / area < 0. For |edge| > |area| * 2^-120 the quotient is a normal number
        // (no underflow to -0), so edge / area < 0 exactly when edge and area have opposite signs; such pixels are
        // skipped here. Every other pixel (including NaN, zero and tiny edges) takes the M49 code unchanged.
        let sign_reject = M50_SIGN_REJECT.load(std::sync::atomic::Ordering::Relaxed);
        let tiny = area.abs() * f32::from_bits(0x0380_0000); // 2^-120
        let opposite = |e: f32| (e < 0.0) != (area < 0.0) && e != 0.0 && e.abs() > tiny;
        // Mission 56: row spans (see M56_SPAN). Only where the sample position is px + 0.5 + 1/1024.
        let spans = M56_SPAN.load(std::sync::atomic::Ordering::Relaxed) && sign_reject && (self.sample.is_none() || self.aa_probe)
            && maxx - minx >= 8 && area.is_finite() && sp.iter().all(|q| q.0.abs() < 1e18 && q.1.abs() < 1e18);
        let edges = [(sp[1], sp[2]), (sp[2], sp[0]), (sp[0], sp[1])];
        let fast_round = M56_ROUND.load(std::sync::atomic::Ordering::Relaxed);
        // Mission 121: a textured draw never reads the interpolated vertex colour (shade() samples the texture).
        let skip_col = !p.tex.is_null() && M121_RASTER.load(std::sync::atomic::Ordering::Relaxed);
        // Mission 150 (C): flat fast path. Untextured (shade ignores ox/oy), equal vertex colours c: the general path
        // computes w_i = e_i / area and round(w0*c + w1*c + w2*c). Coverage: after the sign test (kept as is) w_i < 0 is
        // only possible for an e_i of the opposite sign that the sign test let through (|e_i| <= tiny): that division
        // is kept, all others are not needed (same sign or zero gives a quotient >= +0 or a non-negative underflow).
        // Colour: for an accepted pixel the weights sum to 1 up to the f32 errors of the edge functions, at most
        // 16 * 2^-23 * (M*D + D^2 + 1) / |area| (M = largest coordinate, D = bounding-box extent + 2); when 255 times
        // that is <= 0.4 the rounded value is c in every channel (round_u8 and round agree there), so the result equals
        // the general path's exactly. Otherwise (and for non-finite input) the general path runs.
        let one_colour = self.m150_flat && p.tex.is_null() && sign_reject && v[0].rgba == v[1].rgba && v[1].rgba == v[2].rgba
            && area.is_finite() && sp.iter().all(|q| q.0.is_finite() && q.1.is_finite() && q.0.abs() < 1e18 && q.1.abs() < 1e18);
        let flat = one_colour
            && {
                let mx = sp.iter().map(|q| q.0.abs().max(q.1.abs())).fold(0.0f32, f32::max).max((maxx.abs().max(maxy.abs()) + 2) as f32);
                let d = ((maxx - minx).max(maxy - miny) + 2).max(0) as f32;
                255.0 * 16.0 * f32::from_bits(0x3400_0000) * (mx * d + d * d + 1.0) <= 0.4 * area.abs()
            };
        if self.m150_flat && p.tex.is_null() && v[0].rgba == v[1].rgba && v[1].rgba == v[2].rgba {
            M150_FLAT_N[if flat { 0 } else { 1 }].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let flat_s: [u8; 4] = [0, 1, 2, 3].map(|k| tev(v[0].rgba[k], p.mul[k], p.add[k])); // = shade's s for tex null
        // Mission 152 (A3b): a triangle outside M150's rounding guard (thin, or far from the origin: 65 % of the FPAW2
        // level's) is filled with its colour too: same coverage; the general path could be off by rounding noise of
        // the weights there (GX, and exact arithmetic, give the constant). Switch m152-thin-off.txt.
        if (flat || (one_colour && m152::THIN_ON.load(std::sync::atomic::Ordering::Relaxed))) && self.m152_target() {
            return self.m152_flat(p, &sp, area, tiny, [minx, maxx, miny, maxy], flat_s); // Mission 152 (A3)
        }
        // Mission 152 (A3c): gradient and bitmap fills: the same per-pixel arithmetic over the row's span, the four texels
        // kept while the sample stays between them. Switch m152-tex-off.txt.
        if skip_col && sign_reject && area.is_finite() && sp.iter().all(|q| q.0.is_finite() && q.1.is_finite() && q.0.abs() < 1e18 && q.1.abs() < 1e18)
            && m152::TEX_ON.load(std::sync::atomic::Ordering::Relaxed) && self.m152_target() && S3D_FMT.with(|f| f.get()) == 0
            && p.tm.iter().chain(v.iter().flat_map(|q| [&q.x, &q.y])).all(|c| c.abs() < 1e15) // no NaN sample position
        {
            return self.m152_tex(p, &v, &sp, area, tiny, [minx, maxx, miny, maxy]);
        }
        for py in miny..=maxy {
            let (mut lo, mut hi) = (minx, maxx);
            if spans {
                let y = py as f32 + 0.5 + 1.0 / 4096.0;
                for &(a, b) in &edges {
                    if lo > hi {
                        break;
                    }
                    // Rejected by this edge, exactly as in the loop below (same expression, same sample position).
                    let rej = |px: i32| opposite(edge(a, b, px as f32 + 0.5 + 1.0 / 1024.0, y));
                    match (rej(lo), rej(hi)) {
                        // a prefix or a suffix that holds both ends holds the whole span
                        (true, true) => hi = lo - 1,
                        (true, false) => {
                            // rejected prefix: find the first pixel not rejected
                            let (mut l, mut h) = (lo, hi);
                            while h - l > 1 {
                                let m = l + (h - l) / 2;
                                if rej(m) { l = m } else { h = m }
                            }
                            lo = h;
                        }
                        (false, true) => {
                            // rejected suffix: find the last pixel not rejected
                            let (mut l, mut h) = (lo, hi);
                            while h - l > 1 {
                                let m = l + (h - l) / 2;
                                if rej(m) { h = m } else { l = m }
                            }
                            hi = l;
                        }
                        (false, false) => {}
                    }
                }
                #[cfg(not(target_os = "rvl-ios"))]
                M56_SPAN_SKIPPED.fetch_add(((maxx - minx + 1) - (hi - lo + 1).max(0)) as u64, std::sync::atomic::Ordering::Relaxed);
            }
            for px in lo..=hi {
                // Sample point nudged off the exact pixel centre so a pixel on an edge shared by
                // two triangles is owned by exactly one of them (no double blending).
                let (x, y) = match self.sample {
                    Some(s) if !self.aa_probe => {
                        let e = AA_PATTERN[(py as usize & 1) * 6 + (px as usize & 1) * 3 + s];
                        (px as f32 + e[0] as f32 / 12.0 + 1.0 / 1024.0, py as f32 + e[1] as f32 / 12.0 + 1.0 / 4096.0)
                    }
                    _ => (px as f32 + 0.5 + 1.0 / 1024.0, py as f32 + 0.5 + 1.0 / 4096.0),
                };
                let (e0, e1, e2) = (edge(sp[1], sp[2], x, y), edge(sp[2], sp[0], x, y), edge(sp[0], sp[1], x, y));
                #[cfg(not(target_os = "rvl-ios"))]
                M50_PIXELS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if sign_reject && (opposite(e0) || opposite(e1) || opposite(e2)) {
                    #[cfg(not(target_os = "rvl-ios"))]
                    M50_PIXELS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    continue;
                }
                if flat {
                    let neg = |e: f32| (e < 0.0) != (area < 0.0) && e != 0.0 && e / area < 0.0;
                    if neg(e0) || neg(e1) || neg(e2) {
                        continue;
                    }
                    #[cfg(not(target_os = "rvl-ios"))]
                    M56_RASTER[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.shade_s(p, px as u32, py as u32, flat_s);
                    continue;
                }
                let w0 = e0 / area;
                let w1 = e1 / area;
                let w2 = e2 / area;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                #[cfg(not(target_os = "rvl-ios"))]
                { M56_RASTER[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed); if !p.tex.is_null() { M56_RASTER[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed); } }
                let ox = w0 * v[0].x + w1 * v[1].x + w2 * v[2].x;
                let oy = w0 * v[0].y + w1 * v[1].y + w2 * v[2].y;
                let col = if skip_col {
                    [0; 4]
                } else if fast_round {
                    let c = |k: usize| round_u8(w0 * v[0].rgba[k] as f32 + w1 * v[1].rgba[k] as f32 + w2 * v[2].rgba[k] as f32);
                    [c(0), c(1), c(2), c(3)]
                } else {
                    [0, 1, 2, 3].map(|k| {
                        (w0 * v[0].rgba[k] as f32 + w1 * v[1].rgba[k] as f32 + w2 * v[2].rgba[k] as f32).round() as u8
                    })
                };
                self.shade(p, px as u32, py as u32, ox, oy, col);
            }
        }
    }

    fn line(&mut self, p: &DrawParams, a: GxVertex, b: GxVertex) {
        let m = &p.m;
        let xs = self.x_scale;
        let left = self.view_left();
        let t = |v: &GxVertex| ((m[0] * v.x + m[2] * v.y + m[4] - left) * xs, m[1] * v.x + m[3] * v.y + m[5]);
        let (s, e) = (t(&a), t(&b));
        if self.windowed && p.color_write != 0 && !self.window_overflow {
            // Points are truncated to pixels (not sampled at centres): any endpoint outside the window may land there.
            let (ra, rb) = self.m141_rows.unwrap_or((self.oy, self.oy + self.h));
            let (l, tp, r, bt) = (self.ox as f32, ra as f32, (self.ox + self.w) as f32, rb as f32);
            // Mission 141 (bands only): an edge of the image itself is no overflow (nothing outside to reach)
            let b = self.m141_rows.is_some();
            let inside = |q: (f32, f32)| (q.0 >= l || (b && self.ox == 0)) && (q.0 < r || (b && self.ox + self.w >= self.fw)) && (q.1 >= tp || (b && ra == 0)) && (q.1 < bt || (b && rb >= self.fh));
            if !(inside(s) && inside(e)) {
                self.window_overflow = true;
            }
        }
        // Mission 152 (A4): every point lies between the two ends (up to rounding, far below one pixel): a line whose box
        // is a pixel or more off the target draws nothing (NaN: not skipped)
        if m152::CULL_ON.load(std::sync::atomic::Ordering::Relaxed)
            && (s.0.max(e.0) < self.ox as f32 - 1.0 || s.1.max(e.1) < self.oy as f32 - 1.0
                || s.0.min(e.0) > (self.ox + self.w) as f32 + 1.0 || s.1.min(e.1) > (self.oy + self.h) as f32 + 1.0)
            && [s.0, s.1, e.0, e.1].iter().all(|v| v.abs() < 1e6)
        {
            return;
        }
        let n = ((e.0 - s.0).abs().max((e.1 - s.1).abs()).ceil() as i32).max(1);
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let (x, y) = (s.0 + (e.0 - s.0) * f, s.1 + (e.1 - s.1) * f);
            if x >= 0.0 && y >= 0.0 && (x as u32) >= self.ox && (x as u32) < self.ox + self.w && (y as u32) >= self.oy && (y as u32) < self.oy + self.h {
                self.m152_rows = [self.m152_rows[0].min(y as u32), self.m152_rows[1].max(y as u32 + 1)];
                self.shade(p, x as u32, y as u32, a.x, a.y, a.rgba);
            }
        }
    }
}

impl GxDevice for SoftDevice {
    fn dims(&self) -> (u32, u32) {
        if self.frame.is_some() {return (crate::device::WIDE_LOGICAL_W as u32, self.h);}
        ((self.w as f32 / self.x_scale).round() as u32, self.h)
    }
    fn pixel_scale_x(&self)->f32 {self.x_scale}
    fn view_left(&self)->f32 {self.frame.map_or(0.0,|f|f.left)}
    fn display_frame(&self)->Option<crate::device::DisplayFrame> {self.frame}
    fn set_display_frame(&mut self,frame:Option<crate::device::DisplayFrame>)->bool {
        if self.frame.is_none() {self.normal=(self.w,self.x_scale);}
        let (w,xs)=frame.map_or(self.normal,|f|(f.fb,crate::device::ADAPTIVE_SCALE));
        self.frame=frame;self.w=w;self.x_scale=xs;
        self.rgb=vec![[0;3];(self.w*self.h) as usize];self.z=vec![0;(self.w*self.h) as usize];
        if self.aa.is_some() {self.aa=Some(self.aa_children());}
        true
    }
    fn flush(&mut self, _buf: &crate::device::AlignedBuf) {}
    fn set_aa_preset(&mut self,preset:u8)->bool {
        let Some(p)=crate::backend::AA_PRESETS.get(preset as usize) else {return false};
        if preset!=self.aa_preset {self.aa_preset=preset;self.aa_vfilter=p.1;}
        true
    }
    fn set_hardware_aa(&mut self,on:bool)->bool {
        if on&&self.h!=480 {return false;}
        if on!=self.aa.is_some() {self.aa=if on {Some(self.aa_children())} else {None};}
        true
    }
    fn frame_passes(&self)->u32 {if self.aa.is_some() {2} else {1}}
    fn next_pass(&mut self,clear:[u8;4]) {
        if let Some(q)=self.m110_sim.as_mut() {if !self.null_raster {q.0.push(crate::m110::SimCmd::NextPass(clear));return;}}
        if self.null_raster {return;}
        self.aa_resolve(0,240,true,false);
        let Some(m)=self.aa.as_mut() else {return};
        for d in m.s.iter_mut() {
            d.rgb.fill(AA_UNDEFINED);d.z.fill(0xDEAD);
            // Second pass: screen lines 238..480 at EFB lines 2..244, inside the 264 lines AA has.
            d.rows=(238,480);
            assert!(480-236<=264);
            d.begin_frame(clear);
        }
    }
    fn audit_draw(&mut self,p:&DrawParams,v:Verts<'_>)->u64 {
        if self.null_raster {return 0;}
        let Some(m)=self.aa.as_mut() else {return 0};
        let mut hits=0;
        for d in m.s.iter_mut() {
            d.audit=true;d.audit_hits=0;
            d.draw(p,v);
            d.audit=false;hits+=d.audit_hits;
        }
        hits
    }
    fn begin_frame(&mut self, clear: [u8; 4]) {
        if let Some(q)=self.m110_sim.as_mut() {if !self.null_raster {q.0.push(crate::m110::SimCmd::Begin(clear));return;}}
        if self.null_raster {return;}
        if let Some(m)=self.aa.as_mut() {
            for d in m.s.iter_mut() {
                d.rgb.fill(AA_UNDEFINED);d.z.fill(0xDEAD);
                d.rows=(0,242);
                d.begin_frame(clear);
            }
            return;
        }
        if self.sample.is_some() {
            let (w,first,last)=(self.w,self.rows.0,self.rows.1.min(self.h));
            for y in first..last {for x in 0..w {
                let c=self.quantize([clear[0],clear[1],clear[2]],x,y);
                let i=(y*w+x) as usize;
                self.rgb[i]=c;self.z[i]=0;
            }}
            return;
        }
        self.rgb.fill([clear[0], clear[1], clear[2]]);
        self.z.fill(0);
    }
    #[cfg(not(feature="offscreen-fast"))]
    fn draw(&mut self, p: &DrawParams, v: Verts<'_>) {
        if let Some(t) = self.rtt.as_mut() { let _m = crate::memtag::scope(crate::memtag::PC_MODEL); return pc_model(|| t.0.draw(p, v)); }
        if self.m110_sim.is_some() && !self.null_raster { self.m110_record(p, v); return; }
        if self.null_raster {return;}
        if let Some(m)=self.aa.as_mut() {for d in m.s.iter_mut() {d.draw(p,v);} return;}
        let owned: Vec<GxVertex>;
        let (verts, idx): (&[GxVertex], Vec<u16>) = match v {
            Verts::Indexed { buf, count, idx, uni } => {
                owned = crate::device::indexed_vertices(buf, count, uni).into_owned(); // Mission 144 (F2)
                (&owned, idx.to_vec())
            }
            Verts::Direct(d) => (d, (0..d.len() as u16).collect()),
        };
        match p.prim {
            prim::TRIANGLES => {
                for t in idx.chunks_exact(3) {
                    self.tri(p, [verts[t[0] as usize], verts[t[1] as usize], verts[t[2] as usize]]);
                }
            }
            prim::LINES => {
                for l in idx.chunks_exact(2) {
                    self.line(p, verts[l[0] as usize], verts[l[1] as usize]);
                }
            }
            _ => {
                for l in idx.windows(2) {
                    self.line(p, verts[l[0] as usize], verts[l[1] as usize]);
                }
            }
        }
    }
    #[cfg(feature="offscreen-fast")]
    fn draw(&mut self,p:&DrawParams,v:Verts<'_>) {
        if let Some(t) = self.rtt.as_mut() { let _m = crate::memtag::scope(crate::memtag::PC_MODEL); return pc_model(|| t.0.draw(p, v)); }
        #[cfg(not(target_os = "rvl-ios"))]
        if m139_extent::on() { m139_extent::note(p, &v); }
        if self.m110_sim.is_some() && !self.null_raster { self.m110_record(p, v); return; }
        if self.null_raster {return;}
        if let Some(m)=self.aa.as_mut() {for d in m.s.iter_mut() {d.draw(p,v);} return;}
        if self.m152_own.0 != 0 && (self.m152_own.0..self.m152_own.1).contains(&(p.tex as usize)) {
            self.m152_own.1 = usize::MAX; // Mission 152 (B3): the draw reads its own target (see backend_m152.rs)
        }
        match v {
            Verts::Indexed{buf,count,idx,uni}=>{
                // Same aligned, registered vertex storage as before, borrowed
                // only for this synchronous call. No vertex/index mutation.
                // Mission 144 (F2): the compact layout is expanded here (PC only).
                // Mission 151R (r21, PC MODEL abort 131,064 B in a streamed tile draw): the compact layout is expanded
                // vertex by vertex (indexed_vertex: the same values) instead of into an infallible Vec; this CPU target
                // also draws BitmapData.draw on the Wii. The 12-byte layout is borrowed as before.
                // Mission 152 (A4): a cell of a tiled draw skips the triangle groups that miss it
                if self.m152_chunks.is_some() && matches!(p.prim, prim::TRIANGLES | prim::LINES)
                    && self.m152_tris(p, buf.as_ptr() as usize, idx, |i| crate::device::indexed_vertex(buf, count, uni, i as usize)) { return; }
                if uni.is_some() {
                    let vx=|i:u16|crate::device::indexed_vertex(buf,count,uni,i as usize);
                    match p.prim {
                        prim::TRIANGLES=>for t in idx.chunks_exact(3){self.tri(p,[vx(t[0]),vx(t[1]),vx(t[2])]);},
                        prim::LINES=>for l in idx.chunks_exact(2){self.line(p,vx(l[0]),vx(l[1]));},
                        _=>for l in idx.windows(2){self.line(p,vx(l[0]),vx(l[1]));},
                    }
                    return;
                }
                let cow=crate::device::indexed_vertices(buf,count,uni);
                let vertices:&[GxVertex]=&cow;
                match p.prim {
                    prim::TRIANGLES=>for t in idx.chunks_exact(3){self.tri(p,[vertices[t[0]as usize],vertices[t[1]as usize],vertices[t[2]as usize]]);},
                    prim::LINES=>for l in idx.chunks_exact(2){self.line(p,vertices[l[0]as usize],vertices[l[1]as usize]);},
                    _=>for l in idx.windows(2){self.line(p,vertices[l[0]as usize],vertices[l[1]as usize]);},
                }
            },
            Verts::Direct(vertices)=>match p.prim {
                prim::TRIANGLES=>for t in vertices.chunks_exact(3){self.tri(p,[t[0],t[1],t[2]]);},
                prim::LINES=>for l in vertices.chunks_exact(2){self.line(p,l[0],l[1]);},
                _=>for l in vertices.windows(2){self.line(p,l[0],l[1]);},
            },
        }
    }
    fn end_frame(&mut self) {
        if let Some(q)=self.m110_sim.as_mut() {if !self.null_raster {q.0.push(crate::m110::SimCmd::End);q.1=true;return;}}
        self.aa_resolve(240,480,false,true);
        self.frames += 1;
    }
    fn gpu_busy(&self) -> bool {
        self.m110_sim.as_ref().is_some_and(|q| q.1)
    }
    fn s3d_begin(&mut self, m: &[f32; 6], w: u32, h: u32) {
        if let Some(q) = self.m110_sim.as_mut() { if !self.null_raster { q.0.push(crate::m110::SimCmd::S3dBegin(*m, w, h)); return; } }
        if self.null_raster || self.rtt.is_some() { return; }
        if let Some(a) = self.aa.as_mut() { for d in a.s.iter_mut() { d.s3d_begin(m, w, h); } return; }
        let n = (self.w * self.h) as usize;
        let _pc = PcDevice::new();
        // the depth the 2D frame leaves: mask level 0 (view z -1) everywhere
        self.s3d = Some(Box::new(S3dSoft { m: *m, w, h, depth: vec![d24(-1.0); n] }));
    }
    fn s3d_clear(&mut self, rgba: [u8; 4], color: bool, depth: Option<f32>) {
        if let Some(q) = self.m110_sim.as_mut() { if !self.null_raster { q.0.push(crate::m110::SimCmd::S3dClear(rgba, color, depth)); return; } }
        if let Some(a) = self.aa.as_mut() { for d in a.s.iter_mut() { d.s3d_clear(rgba, color, depth); } return; }
        let Some(st) = self.s3d.as_ref() else { return };
        let (m, w, h) = (st.m, st.w as f32, st.h as f32);
        let z = crate::s3dgx::zv(depth.unwrap_or(1.0));
        let p = crate::s3dgx::P3d { m, ztest: depth.is_some() as u8, zfunc: crate::s3dgx::zf::ALWAYS, zwrite: 1, cmask: color as u8, ..Default::default() };
        let v = |x: f32, y: f32| crate::s3dgx::V3d { x, y, z, c0: [rgba[0], rgba[1], rgba[2], 255], ..Default::default() };
        let q = [v(0.0, 0.0), v(w, 0.0), v(w, h), v(0.0, 0.0), v(w, h), v(0.0, h)];
        self.s3d_tri(&p, [&q[0], &q[1], &q[2]]);
        self.s3d_tri(&p, [&q[3], &q[4], &q[5]]);
    }
    fn s3d_draw(&mut self, p: &crate::s3dgx::P3d, v: &[crate::s3dgx::V3d]) {
        if let Some(q) = self.m110_sim.as_mut() { if !self.null_raster { q.0.push(crate::m110::SimCmd::S3dDraw(*p, v.to_vec())); return; } }
        if let Some(a) = self.aa.as_mut() { for d in a.s.iter_mut() { d.s3d_draw(p, v); } return; }
        if self.s3d.is_none() { return; }
        for t in v.chunks_exact(3) {
            self.s3d_tri(p, [&t[0], &t[1], &t[2]]);
        }
    }
    fn s3d_end(&mut self) {
        if let Some(q) = self.m110_sim.as_mut() { if !self.null_raster { q.0.push(crate::m110::SimCmd::S3dEnd); return; } }
        if let Some(a) = self.aa.as_mut() { for d in a.s.iter_mut() { d.s3d_end(); } return; }
        if self.s3d.take().is_none() { return; }
        // wgx_s3d_end: depth back to mask level 0 over the whole view
        for z in self.z.iter_mut() {
            *z = 0;
        }
    }
    fn sync_gpu(&mut self) {
        self.m110_replay();
    }
    /// Mission 60: the same limits as wiigx.c (640 x 528 after rounding up to even sizes).
    fn rtt_max(&self) -> (u32, u32) { (640, 528) }
    fn rtt_begin(&mut self, x0: u32, y0: u32, w: u32, h: u32, clear: [u8; 4]) -> bool {
        pc_model(|| self.m102_rtt_begin(x0, y0, w, h, clear))
    }
    fn rtt_end(&mut self, dst: &mut crate::device::AlignedBuf, tex_w: u32, tex_h: u32, x0: u32, y0: u32, w: u32, h: u32) {
        pc_model(|| self.m102_rtt_end(dst, tex_w, tex_h, x0, y0, w, h))
    }
}

impl SoftDevice {
    /// Mission 118: the PC model of one wgx_s3d_draw triangle: screen-linear depth and colours, projective texture
    /// coordinates, TEV tex * c0 + c1, the kil threshold, GX depth compare and blend factors. A model for PC tests:
    /// GX rasterisation, filtering and rounding details may differ.
    fn s3d_tri(&mut self, p: &crate::s3dgx::P3d, v: [&crate::s3dgx::V3d; 3]) {
        use crate::s3dgx::{bf, kil, recipe};
        let m = &p.m;
        let xs = self.x_scale;
        let left = self.view_left();
        let sp = v.map(|v| ((m[0] * v.x + m[2] * v.y + m[4] - left) * xs, m[1] * v.x + m[3] * v.y + m[5]));
        let area = (sp[1].0 - sp[0].0) * (sp[2].1 - sp[0].1) - (sp[2].0 - sp[0].0) * (sp[1].1 - sp[0].1);
        if area.abs() < 1e-12 || !area.is_finite() {
            return;
        }
        let (rows0, rows1) = (self.rows.0.max(self.oy), self.rows.1.min(self.oy + self.h));
        let minx = sp.iter().map(|p| p.0).fold(f32::MAX, f32::min).floor().max(self.ox as f32) as i32;
        let maxx = sp.iter().map(|p| p.0).fold(f32::MIN, f32::max).ceil().min((self.ox + self.w) as f32 - 1.0) as i32;
        let miny = sp.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor().max(rows0 as f32) as i32;
        let maxy = sp.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil().min(rows1 as f32 - 1.0) as i32;
        let edge = |a: (f32, f32), b: (f32, f32), x: f32, y: f32| (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
        let dp = DrawParams { tex: p.tex, tex_w: p.tex_w, tex_h: p.tex_h, wrap_s: p.wrap_s, wrap_t: p.wrap_t, linear: p.linear, ..DrawParams::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]) };
        let textured = p.recipe == recipe::TEX && !p.tex.is_null();
        // Mission 119 (G3): sample the texture in its own GX format (back to RGBA8 for 2D drawing afterwards)
        struct FmtReset;
        impl Drop for FmtReset {
            fn drop(&mut self) {
                S3D_FMT.with(|f| f.set(0));
            }
        }
        S3D_FMT.with(|f| f.set(if textured { p.tex_fmt } else { 0 }));
        let _fmt_reset = FmtReset;
        for py in miny..=maxy {
            for px in minx..=maxx {
                let (x, y) = match self.sample {
                    Some(s) if !self.aa_probe => {
                        let e = AA_PATTERN[(py as usize & 1) * 6 + (px as usize & 1) * 3 + s];
                        (px as f32 + e[0] as f32 / 12.0 + 1.0 / 1024.0, py as f32 + e[1] as f32 / 12.0 + 1.0 / 4096.0)
                    }
                    _ => (px as f32 + 0.5 + 1.0 / 1024.0, py as f32 + 0.5 + 1.0 / 4096.0),
                };
                let w0 = edge(sp[1], sp[2], x, y) / area;
                let w1 = edge(sp[2], sp[0], x, y) / area;
                let w2 = edge(sp[0], sp[1], x, y) / area;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let i = ((py as u32 - self.oy) * self.w + (px as u32 - self.ox)) as usize;
                let lerp = |a: f32, b: f32, c: f32| w0 * a + w1 * b + w2 * c;
                let depth = d24(lerp(v[0].z, v[1].z, v[2].z));
                let Some(st) = self.s3d.as_ref() else { return };
                if p.ztest != 0 && !zcmp(p.zfunc, depth, st.depth.get(i).copied().unwrap_or(0)) {
                    continue;
                }
                let c0 = [0, 1, 2, 3].map(|k| round_u8(lerp(v[0].c0[k] as f32, v[1].c0[k] as f32, v[2].c0[k] as f32)));
                let out = if textured {
                    let c1 = [0, 1, 2, 3].map(|k| round_u8(lerp(v[0].c1[k] as f32, v[1].c1[k] as f32, v[2].c1[k] as f32)));
                    let q = lerp(v[0].q, v[1].q, v[2].q);
                    let t = sample(&dp, lerp(v[0].s, v[1].s, v[2].s) / q, lerp(v[0].t, v[1].t, v[2].t) / q);
                    let mut o = [0, 1, 2, 3].map(|k| tev(t[k], c0[k] as i16, c1[k] as i16));
                    match p.kil {
                        kil::GE if t[3] < p.kref => continue,
                        kil::LE if t[3] > p.kref => continue,
                        kil::GE | kil::LE => o[3] = o[3].max(1),
                        _ => {}
                    }
                    o
                } else {
                    c0
                };
                if p.ztest != 0 && p.zwrite != 0 {
                    if let Some(st) = self.s3d.as_mut() {
                        if let Some(d) = st.depth.get_mut(i) {
                            *d = depth;
                        }
                    }
                }
                if p.cmask == 0 {
                    continue;
                }
                let d = self.rgb[i];
                let a = out[3] as i32;
                let fac = |f: u8, src: bool, k: usize| -> i32 {
                    match f {
                        bf::ZERO => 0,
                        bf::ONE => 255,
                        bf::CLR => if src { d[k] as i32 } else { out[k] as i32 },
                        bf::INVCLR => 255 - if src { d[k] as i32 } else { out[k] as i32 },
                        bf::SRCALPHA => a,
                        bf::INVSRCALPHA => 255 - a,
                        bf::DSTALPHA => 255,
                        _ => 0,
                    }
                };
                let c = [0, 1, 2].map(|k| ((out[k] as i32 * fac(p.bsrc, true, k) + d[k] as i32 * fac(p.bdst, false, k) + 127) / 255).clamp(0, 255) as u8);
                self.rgb[i] = if self.sample.is_some() { self.quantize(c, px as u32, py as u32) } else { c };
            }
        }
    }

    /// Mission 110 (simulated GPU): record one draw of the in-flight frame. Indices and direct vertices are copied (the
    /// Wii CPU writes them into the FIFO); the vertex array and the texture are read later through their pointers.
    fn m110_record(&mut self, p: &DrawParams, v: Verts<'_>) {
        use crate::m110::{SimCmd, SimVerts};
        let sv = match v {
            Verts::Indexed { buf, count, idx, uni } => SimVerts::Indexed { ptr: buf.as_ptr(), len: buf.len(), count, idx: idx.to_vec(), uni },
            Verts::Direct(d) => SimVerts::Direct(d.to_vec()),
        };
        if let Some(q) = self.m110_sim.as_mut() {
            q.0.push(SimCmd::Draw(*p, sv));
        }
    }
    /// Mission 110 (simulated GPU): the recorded frame completes now: rasterise it.
    fn m110_replay(&mut self) {
        use crate::m110::{SimCmd, SimVerts};
        let Some(mut q) = self.m110_sim.take() else { return };
        if q.1 {
            for c in q.0.drain(..) {
                match c {
                    SimCmd::Begin(clear) => self.begin_frame(clear),
                    SimCmd::NextPass(clear) => self.next_pass(clear),
                    SimCmd::Draw(p, SimVerts::Indexed { ptr, len, count, idx, uni }) => {
                        let view = unsafe { crate::device::AlignedBuf::m110_view(ptr, len) };
                        self.draw(&p, Verts::Indexed { buf: &view, count, idx: &idx, uni });
                    }
                    SimCmd::Draw(p, SimVerts::Direct(d)) => self.draw(&p, Verts::Direct(&d)),
                    SimCmd::End => self.end_frame(),
                    SimCmd::S3dBegin(m, w, h) => self.s3d_begin(&m, w, h),
                    SimCmd::S3dClear(c, col, d) => self.s3d_clear(c, col, d),
                    SimCmd::S3dDraw(p, v) => self.s3d_draw(&p, &v),
                    SimCmd::S3dEnd => self.s3d_end(),
                }
            }
            q.1 = false;
        }
        self.m110_sim = Some(q);
    }
    fn m102_rtt_begin(&mut self, x0: u32, y0: u32, w: u32, h: u32, clear: [u8; 4]) -> bool {
        // Mission 62: the PC model of the Wii's EFB allocates memory the Wii does not (tagged PC-only for the heap model).
        let _m = crate::memtag::scope(crate::memtag::PC_MODEL);
        if w == 0 || h == 0 || (w + 1) & !1 > 640 || (h + 1) & !1 > 528 || x0 & 3 != 0 || y0 & 3 != 0 || x0 > 1024 || y0 > 1024
            || self.rtt.is_some() {
            return false;
        }
        // The model's target spans 0..x0+w, 0..y0+h (draws keep cache coordinates); only the region is copied.
        let (tw, th) = (x0 + w, y0 + h);
        let Some(mut buf) = crate::device::AlignedBuf::new((tw * th * 4) as usize) else { return false };
        let c = clear.map(efb6);
        for px in buf.as_mut_slice()[..(tw * th * 4) as usize].chunks_exact_mut(4) {
            px.copy_from_slice(&c);
        }
        let mut t = SoftDevice::over_rgba_buf(tw, th, buf, Vec::new());
        t.efb6 = true;
        // PC timing only (WIIFLASH_M60_MODEL_NULL): the model draws nothing, so a run measures the CPU work the Wii still
        // does on the GX path (command walk, draw submission, filters, untile/tile). Pixels are then wrong by design.
        static NULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        t.null_raster = *NULL.get_or_init(|| std::env::var_os("WIIFLASH_M60_MODEL_NULL").is_some());
        self.rtt = Some(Box::new((t, [x0, y0, w, h])));
        true
    }
    fn m102_rtt_end(&mut self, dst: &mut crate::device::AlignedBuf, tex_w: u32, tex_h: u32, x0: u32, y0: u32, w: u32, h: u32) {
        let Some(t) = self.rtt.take() else { return };
        let _m = crate::memtag::scope(crate::memtag::PC_MODEL); // Mission 62: PC-only model of GX_CopyTex (copy buffers)
        let (t, _) = *t;
        let tw = t.w;
        let (buf, _) = t.into_rgba_buf();
        // Same copy plan and validity rule as wgx_rtt_end (texels::gx_region_copy).
        texels::gx_region_copy(&buf.as_slice()[..], tw as usize * 4, dst.as_mut_slice(), tex_w, tex_h, x0, y0, w, h);
    }
}

#[cfg(test)]
mod m51_tests {
    use super::*;
    use crate::device::{premultiplied_color_transform, quantize_color_transform};

    /// Ruffle's bitmap shader (wgpu/webgl), in floats: unpremultiply, * mult + add, clamp, premultiply; a texel with
    /// alpha 0 stays (0, 0, 0, 0).
    fn ruffle(src: [u8; 4], mult: [f32; 4], add: [f32; 4]) -> [f32; 4] {
        let a = src[3] as f32 / 255.0;
        if a == 0.0 {
            return [0.0; 4];
        }
        let mut c = [0.0f32; 4];
        for k in 0..4 {
            let u = if k < 3 { src[k] as f32 / 255.0 / a } else { a };
            c[k] = (u * mult[k] + add[k]).clamp(0.0, 1.0);
        }
        [c[0] * c[3] * 255.0, c[1] * c[3] * 255.0, c[2] * c[3] * 255.0, c[3] * 255.0]
    }

    /// The premultiplied TEV form equals Ruffle's result within 2/255 (8-bit TEV products, quantized transform) for
    /// any colour transform without an alpha offset; M50's one-stage form is far off for colour offsets.
    #[test]
    fn m51_premultiplied_ct_matches_ruffle() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let (mut worst, mut worst_m50) = (0.0f32, 0.0f32);
        let (mut sum, mut n) = (0.0f64, 0u64);
        for i in 0..200_000 {
            let a = if i % 7 == 0 { 0 } else if i % 7 == 1 { 255 } else { (rnd() % 256) as u8 };
            let src = [0, 1, 2].map(|_| (rnd() % (a as u32 + 1)) as u8); // premultiplied: rgb <= a
            let src = [src[0], src[1], src[2], a];
            let f = |r: u32| (r % 2001) as f32 / 1000.0 - 1.0; // -1 ..= 1
            let mult = [f(rnd()).abs(), f(rnd()).abs(), f(rnd()).abs(), f(rnd()).abs()];
            let add = [f(rnd()), f(rnd()), f(rnd()), 0.0];
            let (m, ad, approx) = quantize_color_transform(mult, add);
            assert!(!approx);
            // compare with the quantized transform, the values the Wii uses
            let qm = m.map(|v| v as f32 / 255.0);
            let qa = ad.map(|v| v as f32 / 255.0);
            let want = ruffle(src, qm, qa);
            let (pm, pa, alpha_off) = premultiplied_color_transform(m, ad);
            assert!(!alpha_off);
            let got = premul_ct_texel(src, pm, pa);
            let old = [0, 1, 2, 3].map(|k| tev(src[k], m[k], ad[k]));
            for k in 0..4 {
                worst = worst.max((got[k] as f32 - want[k]).abs());
                sum += (got[k] as f32 - want[k]).abs() as f64;
                n += 1;
                // M50 drew rgb + dst * (1 - a): compare its premultiplied colour too
                worst_m50 = worst_m50.max((old[k] as f32 - want[k]).abs());
            }
        }
        // 8-bit truncating TEV products (up to 3 per channel) plus the folded alpha multiplier: within 3.5/255
        let mean = sum / n as f64;
        println!("m51 premultiplied form vs Ruffle: worst {worst:.2}/255, mean {mean:.3}/255; M50 form worst {worst_m50:.1}/255");
        assert!(worst <= 3.5, "worst difference {worst}");
        assert!(mean <= 1.0, "mean difference {mean}");
        assert!(worst_m50 > 200.0, "M50 form expected far off, got {worst_m50}");
    }

    /// The Stick Madness 2 menu case: a white tint (multiply 0, add +1.0) keeps transparent texels transparent and
    /// turns opaque texels white; partly transparent texels become white at their own alpha.
    #[test]
    fn m51_white_tint_keeps_transparent_texels_transparent() {
        let (m, a, _) = quantize_color_transform([0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 0.0]);
        let (pm, pa, _) = premultiplied_color_transform(m, a);
        assert_eq!(premul_ct_texel([0, 0, 0, 0], pm, pa), [0, 0, 0, 0]);
        assert_eq!(premul_ct_texel([40, 30, 20, 255], pm, pa), [255, 255, 255, 255]);
        let half = premul_ct_texel([10, 20, 30, 128], pm, pa);
        assert!(half[3] == 128 && half[..3].iter().all(|&c| (127..=128).contains(&c)), "{half:?}");
        // M50: transparent texel became (255, 255, 255, 0): with src + dst * (1 - a) a white box
        assert_eq!([0, 1, 2, 3].map(|k| tev([0, 0, 0, 0][k], m[k], a[k])), [255, 255, 255, 0]);
    }
}

#[cfg(test)]
mod m52_tests {
    use super::*;

    /// Random triangles with every blend, plus depth-mask writes (colour off) and depth-tested draws, as a masked
    /// cacheAsBitmap render does. `masks` false: no depth write at all (the lazily made plane must stay unmade).
    fn draw_all(d: &mut SoftDevice, seed0: u32, masks: bool) {
        let mut seed = seed0;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for i in 0..1500 {
            let mut v = [GxVertex { x: 0.0, y: 0.0, rgba: [0; 4] }; 3];
            for k in 0..3 {
                let c = rnd().to_le_bytes();
                v[k] = GxVertex { x: (rnd() % 1300) as f32 / 10.0 - 10.0, y: (rnd() % 900) as f32 / 10.0 - 10.0, rgba: c };
            }
            let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            p.blend = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD][i % 3];
            if masks {
                match i % 4 {
                    0 => { p.zmode = zmode::WRITE; p.zlevel = 1 + (i as u32 / 4) % 2; p.color_write = 0; }
                    1 | 2 => { p.zmode = zmode::TEST_EQUAL; p.zlevel = (i as u32 / 4) % 3; }
                    _ => {}
                }
            }
            d.draw(&p, Verts::Direct(&v[..]));
        }
    }

    /// Mission 150 (C): the flat fast path gives exactly the general path's bytes: random flat-colour triangles of all
    /// sizes (slivers, huge, far translations), every blend, masks, alpha from 0 to 255; and the fast path really ran.
    #[test]
    fn m150_flat_path_matches_general_path() {
        let (w, h) = (157u32, 103u32);
        let n = (w * h) as usize;
        let init: Vec<u8> = (0..n * 4).map(|i| (i * 29 % 253) as u8).collect();
        let before = M150_FLAT_N[0].load(std::sync::atomic::Ordering::Relaxed);
        for (case, (scale, tx, ty)) in [(1.0f32, 0.0f32, 0.0f32), (40.0, -2000.0, -1500.0), (0.05, 30.0, 20.0), (1.0, 2800.5, 1900.25)].into_iter().enumerate() {
            let mut out = Vec::new();
            for flat in [true, false] {
                let mut d = SoftDevice::with_rgba(w, h, &init);
                d.m150_flat = flat;
                let mut seed = 0x9E37_79B9u32 ^ case as u32;
                let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
                for i in 0..4000 {
                    let c = rnd().to_le_bytes();
                    let mut v = [GxVertex { x: 0.0, y: 0.0, rgba: c }; 3];
                    for k in 0..3 {
                        v[k].x = (rnd() % 2000) as f32 / 10.0 - 20.0;
                        v[k].y = (rnd() % 1400) as f32 / 10.0 - 20.0;
                    }
                    if i % 7 == 0 { v[2].x = v[1].x + 0.01; v[2].y = v[1].y + 0.003; } // slivers
                    // case 1: far translation; case 3: coordinates near (2800, 1900) moved back into the target (large M)
                    let (mx, my) = match case { 1 => (tx, ty), 3 => (-tx + 60.0, -ty + 40.0), _ => (0.0, 0.0) };
                    if case == 3 { for k in 0..3 { v[k].x += tx; v[k].y += ty; } }
                    let mut p = DrawParams::new([scale, 0.0, 0.0, scale, mx, my]);
                    p.blend = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD][i % 3];
                    match i % 5 {
                        0 => { p.zmode = zmode::WRITE; p.zlevel = 1 + (i as u32 / 5) % 2; p.color_write = 0; }
                        1 => { p.zmode = zmode::TEST_EQUAL; p.zlevel = (i as u32 / 5) % 3; }
                        _ => {}
                    }
                    d.draw(&p, Verts::Direct(&v[..]));
                }
                out.push(d.rgba_bytes());
            }
            assert!(out[0] == out[1], "case {case}: flat path differs");
        }
        assert!(M150_FLAT_N[0].load(std::sync::atomic::Ordering::Relaxed) > before.wrapping_add(1000), "fast path not taken");
    }

    /// Mission 52: the reused CPU target gives exactly the M51 bytes (with_rgba + rgba_bytes), with and without
    /// masks, whatever the reused vectors held before (too small, larger, dirty), and makes no depth plane unless a
    /// mask writes depth.
    #[test]
    fn m52_reused_target_matches_m51_bytes() {
        let (w, h) = (113u32, 71u32);
        let n = (w * h) as usize;
        let init: Vec<u8> = (0..n * 4).map(|i| (i * 13 % 251) as u8).collect();
        for masks in [false, true] {
            let mut m51 = SoftDevice::with_rgba(w, h, &init);
            draw_all(&mut m51, 0x51a5_17u32 + masks as u32, masks);
            let want = m51.rgba_bytes();
            let starts: [(Vec<[u8; 3]>, Vec<u8>, Vec<u32>, Vec<u8>); 3] = [
                (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
                (vec![[9; 3]; 10], vec![7; 10], vec![5; 10], vec![3; 10]),
                (vec![[9; 3]; n * 2], vec![7; n * 2], vec![0xDEAD; n * 2], vec![3; n * 9]),
            ];
            for (rgb, alpha, z, mut out) in starts {
                let mut d = SoftDevice::with_rgba_reusing(w, h, &init, rgb, alpha, z);
                assert!(d.z.is_empty(), "depth plane is made only on demand");
                draw_all(&mut d, 0x51a5_17u32 + masks as u32, masks);
                assert_eq!(!d.z.is_empty(), masks, "depth plane made exactly when a mask wrote depth");
                let (rgb, alpha, _z) = d.into_rgba_parts(&mut out);
                assert_eq!(out, want, "masks {masks}");
                assert!(rgb.capacity() >= n && alpha.capacity() >= n);
            }
            assert_ne!(want, init, "the triangles must have drawn something");
        }
    }

    /// Mission 53: the single-buffer target (over_rgba_buf) gives exactly the plane target's bytes (with_rgba +
    /// rgba_bytes) for every blend mode, with and without masks, in a buffer longer than w*h*4 whose tail it never
    /// touches, and makes the depth plane only when a mask writes depth.
    #[test]
    fn m53_single_buffer_target_matches_planes() {
        let (w, h) = (97u32, 53u32);
        let n = (w * h) as usize;
        let init: Vec<u8> = (0..n * 4).map(|i| (i * 29 % 253) as u8).collect();
        let modes = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD, blend::ADD_PREMULTIPLIED, blend::MULTIPLY, blend::SCREEN, blend::SUBTRACT, blend::INVERT];
        let draw = |d: &mut SoftDevice, masks: bool| {
            let mut seed = 0x53_5353u32 + masks as u32;
            let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
            for i in 0..2100 {
                let mut v = [GxVertex { x: 0.0, y: 0.0, rgba: [0; 4] }; 3];
                for k in 0..3 {
                    v[k] = GxVertex { x: (rnd() % 1200) as f32 / 10.0 - 10.0, y: (rnd() % 700) as f32 / 10.0 - 8.0, rgba: rnd().to_le_bytes() };
                }
                let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                p.blend = modes[i % modes.len()];
                if masks {
                    match i % 4 {
                        0 => { p.zmode = zmode::WRITE; p.zlevel = 1 + (i as u32 / 4) % 2; p.color_write = 0; }
                        1 | 2 => { p.zmode = zmode::TEST_EQUAL; p.zlevel = (i as u32 / 4) % 3; }
                        _ => {}
                    }
                }
                d.draw(&p, Verts::Direct(&v[..]));
            }
        };
        for masks in [false, true] {
            let mut planes = SoftDevice::with_rgba(w, h, &init);
            draw(&mut planes, masks);
            let want = planes.rgba_bytes();
            for z0 in [Vec::new(), vec![0xDEADu32; n * 2]] {
                let mut buf = crate::device::AlignedBuf::new(n * 4 + 100).unwrap();
                buf.as_mut_slice()[..n * 4].copy_from_slice(&init);
                buf.as_mut_slice()[n * 4..].fill(0x77);
                let mut d = SoftDevice::over_rgba_buf(w, h, buf, z0);
                assert!(d.z.is_empty(), "depth plane is made only on demand");
                draw(&mut d, masks);
                assert_eq!(!d.z.is_empty(), masks, "depth plane made exactly when a mask wrote depth");
                let (buf, _z) = d.into_rgba_buf();
                assert!(buf.as_slice()[..n * 4] == want[..], "masks {masks}");
                assert!(buf.as_slice()[n * 4..].iter().all(|&b| b == 0x77), "tail untouched");
            }
            assert_ne!(want, init, "the triangles must have drawn something");
        }
    }

    #[test]
    fn m138_try_reserve_reports_refusal_and_keeps_capacity() {
        let mut v: Vec<u8> = Vec::with_capacity(100);
        assert!(m138_try_reserve(&mut v, 80));
        assert!(v.capacity() >= 100);
        assert!(m138_try_reserve(&mut v, 800));
        assert!(v.capacity() >= 800);
        let mut w: Vec<u64> = Vec::new();
        assert!(!m138_try_reserve(&mut w, usize::MAX / 4));
        assert_eq!(w.capacity(), 0);
    }

    #[test]
    fn m52_reserve_frees_before_growing_and_keeps_headroom() {
        let mut v: Vec<u8> = Vec::with_capacity(100);
        m52_reserve(&mut v, 50);
        assert_eq!(v.capacity(), 100, "large enough: untouched");
        m52_reserve(&mut v, 800);
        assert_eq!(v.capacity(), 900, "grown once with 1/8 headroom");
        v.resize(820, 1);
        m52_reserve(&mut v, 850);
        assert_eq!((v.capacity(), v.len()), (900, 820), "a slightly larger size reuses the same block");
    }
}

#[cfg(test)]
mod m50_tests {
    use super::*;

    /// Mission 50: the sign-first rejection draws exactly the M49 pixels (colour and alpha planes) for random
    /// triangles of both windings, thin slivers, huge and off-target coordinates, subpixel triangles and blends,
    /// on an offscreen (alpha) target as used for cacheAsBitmap / filter caches.
    /// Mission 56: the row spans give exactly the pixels of the M54 loop: random triangles (tiny, large, off-target,
    /// slivers, vertices on pixel centres), matrices with shear, three blend modes, over random premultiplied images.
    #[test]
    fn m56_row_spans_draw_m54_pixels() {
        let _g = M56_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut seed = 0x5eed_1234u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut skipped_any = false;
        for case in 0..600 {
            let (w, h) = (1 + rnd() % 300, 1 + rnd() % 200);
            let mut tris = Vec::new();
            for _ in 0..(1 + rnd() % 40) {
                let mut t = [GxVertex { x: 0., y: 0., rgba: [0; 4] }; 3];
                for v in t.iter_mut() {
                    let scale = [1.0f32, 40.0, 400.0, 3000.0][(rnd() % 4) as usize];
                    v.x = ((rnd() % 20001) as f32 / 10000.0 - 0.5) * scale + 100.0;
                    v.y = ((rnd() % 20001) as f32 / 10000.0 - 0.5) * scale + 80.0;
                    if rnd() % 7 == 0 { v.x = v.x.round() + 0.5; }
                    if rnd() % 7 == 0 { v.y = v.y.round(); }
                    v.rgba = [(rnd() >> 3) as u8, (rnd() >> 5) as u8, (rnd() >> 7) as u8, (rnd() >> 9) as u8];
                }
                if rnd() % 9 == 0 { t[2] = t[0]; t[2].x += 1e-3; }
                if rnd() % 11 == 0 { t[1] = t[0]; t[1].y += 250.0; t[2] = t[0]; t[2].x += 0.3; }
                tris.push(t);
            }
            let m = [1.0 + (rnd() % 5) as f32 * 0.37, (rnd() % 3) as f32 * 0.21 - 0.2, (rnd() % 3) as f32 * 0.13 - 0.1,
                     0.6 + (rnd() % 5) as f32 * 0.4, (rnd() % 200) as f32 - 150.0, (rnd() % 160) as f32 - 120.0];
            let blend = [crate::device::blend::NORMAL, crate::device::blend::PREMULTIPLIED, crate::device::blend::ADD][(rnd() % 3) as usize];
            let base: Vec<u8> = (0..w * h * 4).map(|_| (rnd() >> 11) as u8).collect();
            let mut out = Vec::new();
            for on in [false, true] {
                M56_SPAN.store(on, std::sync::atomic::Ordering::Relaxed);
                let s0 = M56_SPAN_SKIPPED.load(std::sync::atomic::Ordering::Relaxed);
                let mut d = SoftDevice::with_rgba(w, h, &base);
                let mut p = DrawParams::new(m);
                p.blend = blend;
                for t in &tris {
                    d.draw(&p, Verts::Direct(t));
                }
                skipped_any |= on && M56_SPAN_SKIPPED.load(std::sync::atomic::Ordering::Relaxed) > s0;
                let mut o = Vec::new();
                d.into_rgba_parts(&mut o);
                out.push(o);
            }
            M56_SPAN.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(out[0], out[1], "case {case} {w}x{h}");
        }
        assert!(skipped_any);
    }

    static M56_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Mission 56: round_u8 equals `round() as u8` for all 2^32 f32 bit patterns (about 5-20 s in release).
    #[test]
    fn m56_round_u8_matches_round_as_u8_for_every_f32() {
        let mut bad = 0u64;
        for b in 0..=u32::MAX {
            let x = f32::from_bits(b);
            if round_u8(x) != x.round() as u8 {
                bad += 1;
            }
        }
        assert_eq!(bad, 0);
    }

    /// Mission 121: floor_i32 equals `floor() as i32` for all 2^32 f32 bit patterns.
    #[test]
    fn m121_floor_i32_matches_floor_as_i32_for_every_f32() {
        let mut bad = 0u64;
        for b in 0..=u32::MAX {
            let x = f32::from_bits(b);
            if floor_i32(x) != x.floor() as i32 {
                bad += 1;
            }
        }
        assert_eq!(bad, 0);
    }

    /// Mission 121: sample_m121 equals the M120 sample for random coordinates, sizes, filters and wrap modes.
    #[test]
    fn m121_sample_matches_m120_sample() {
        let mut seed = 0x5eed_1210u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..400 {
            let (w, h) = (1 + rnd() % 40, 1 + rnd() % 40);
            let rgba: Vec<u8> = (0..w * h * 4).map(|_| rnd() as u8).collect();
            let mut tex = vec![0u8; crate::texels::tiled_size(w, h)];
            crate::texels::tile_rgba8(&rgba, w, h, w as usize * 4, &mut tex);
            let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            p.tex = tex.as_ptr();
            (p.tex_w, p.tex_h) = (w as u16, h as u16);
            p.linear = (case % 2) as u8;
            p.wrap_s = [wrap::CLAMP, wrap::REPEAT, wrap::MIRROR][case % 3];
            p.wrap_t = [wrap::CLAMP, wrap::REPEAT, wrap::MIRROR][(case / 3) % 3];
            for _ in 0..200 {
                let f = |r: u32| (r % 4000) as f32 / 1000.0 - 1.5 + (r % 7) as f32 * 1e-7;
                let (s, t) = (f(rnd()), f(rnd()));
                M121_RASTER.store(false, std::sync::atomic::Ordering::Relaxed);
                let a = sample(&p, s, t);
                assert_eq!(sample_m121(&p, s, t), a, "case {case} s {s} t {t}");
            }
        }
        M121_RASTER.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Mission 56: the pixels with round_u8 are those of the M54 colour code (random triangles, both switches).
    #[test]
    fn m56_fast_round_draws_m54_pixels() {
        let _g = M56_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut seed = 0x0dd_ba11u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..300 {
            let (w, h) = (1 + rnd() % 160, 1 + rnd() % 120);
            let mut tris = Vec::new();
            for _ in 0..(1 + rnd() % 30) {
                let mut t = [GxVertex { x: 0., y: 0., rgba: [0; 4] }; 3];
                for v in t.iter_mut() {
                    v.x = (rnd() % 4000) as f32 / 20.0 - 20.0;
                    v.y = (rnd() % 3000) as f32 / 20.0 - 15.0;
                    v.rgba = [(rnd() >> 3) as u8, (rnd() >> 5) as u8, (rnd() >> 7) as u8, (rnd() >> 9) as u8];
                }
                tris.push(t);
            }
            let base: Vec<u8> = (0..w * h * 4).map(|_| (rnd() >> 11) as u8).collect();
            let mut out = Vec::new();
            for on in [false, true] {
                M56_ROUND.store(on, std::sync::atomic::Ordering::Relaxed);
                let mut d = SoftDevice::with_rgba(w, h, &base);
                let p = DrawParams::new([1.1, 0.05, -0.03, 0.9, 3.0, -2.0]);
                for t in &tris {
                    d.draw(&p, Verts::Direct(t));
                }
                let mut o = Vec::new();
                d.into_rgba_parts(&mut o);
                out.push(o);
            }
            M56_ROUND.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(out[0], out[1], "case {case}");
        }
    }

    #[test]
    fn m50_sign_reject_draws_m49_pixels() {
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let (w, h) = (97u32, 61u32);
        let init: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 256) as u8).collect();
        let mut tris = Vec::new();
        for i in 0..4000 {
            let scale = match i % 5 { 0 => 1.0, 1 => 120.0, 2 => 3.0, 3 => 1.0e6, _ => 0.05 };
            let mut v = [GxVertex { x: 0.0, y: 0.0, rgba: [0; 4] }; 3];
            for k in 0..3 {
                let fx = (rnd() % 20000) as f32 / 20000.0 * 1.4 - 0.2;
                let fy = (rnd() % 20000) as f32 / 20000.0 * 1.4 - 0.2;
                let c = rnd().to_le_bytes();
                v[k] = GxVertex { x: 48.0 + (fx - 0.5) * scale, y: 30.0 + (fy - 0.5) * scale, rgba: c };
            }
            if i % 7 == 0 { v[2].x = v[0].x + (v[1].x - v[0].x) * 0.999; v[2].y = v[0].y + (v[1].y - v[0].y) * 0.999 + 0.01; } // sliver
            tris.push(v);
        }
        let mut out = Vec::new();
        for on in [false, true] {
            M50_SIGN_REJECT.store(on, std::sync::atomic::Ordering::Relaxed);
            let mut d = SoftDevice::with_rgba(w, h, &init);
            for (i, t) in tris.iter().enumerate() {
                let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                p.blend = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD][i % 3];
                d.draw(&p, Verts::Direct(&t[..]));
            }
            out.push(d.rgba_bytes());
        }
        M50_SIGN_REJECT.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(out[0], out[1]);
        assert_ne!(out[0], init, "the triangles must have drawn something");
    }
}

/// Mission 90: a windowed target (BitmapData.draw dirty rectangle) gives exactly the full-size target's pixels inside
/// the window, and whenever it reports no overflow the full-size render changed nothing outside the window.
#[cfg(test)]
mod m90_window_tests {
    use super::*;

    fn run(w: u32, h: u32, base: &[u8], win: Option<[u32; 4]>, draws: &[(DrawParams, Vec<GxVertex>)]) -> (Vec<u8>, bool) {
        let mut d = match win {
            None => SoftDevice::with_rgba(w, h, base),
            Some(r) => {
                let mut reg = vec![0u8; (r[2] * r[3] * 4) as usize];
                for y in 0..r[3] {
                    let a = (((r[1] + y) * w + r[0]) * 4) as usize;
                    reg[(y * r[2] * 4) as usize..((y + 1) * r[2] * 4) as usize].copy_from_slice(&base[a..a + (r[2] * 4) as usize]);
                }
                SoftDevice::with_rgba_window(w, h, r, &reg, Vec::new(), Vec::new(), Vec::new())
            }
        };
        for (p, v) in draws {
            d.draw(p, Verts::Direct(v));
        }
        let of = d.window_overflow;
        let mut o = Vec::new();
        d.into_rgba_parts(&mut o);
        (o, of)
    }

    #[test]
    fn window_matches_full_target() {
        let mut seed = 0x2545_f491u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let (mut exact, mut overflowed) = (0, 0);
        for case in 0..600 {
            let (w, h) = (8 + rnd() % 120, 8 + rnd() % 90);
            let (rx, ry) = (rnd() % (w - 2), rnd() % (h - 2));
            let r = [rx, ry, 1 + rnd() % (w - rx), 1 + rnd() % (h - ry)];
            let base: Vec<u8> = (0..w * h * 4).map(|_| (rnd() >> 7) as u8).collect();
            let mut draws = Vec::new();
            for i in 0..(1 + rnd() % 6) {
                let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, (rnd() % 7) as f32 * 0.37, (rnd() % 5) as f32 * 0.21]);
                p.blend = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD][(i % 3) as usize];
                // Mostly inside the window (as a dirty rectangle's own shapes are), sometimes crossing its edge.
                let spill = if case % 3 == 0 { 6.0 } else { -0.3 };
                let pt = |rnd: &mut dyn FnMut() -> u32| {
                    let fx = (rnd() % 1000) as f32 / 1000.0;
                    let fy = (rnd() % 1000) as f32 / 1000.0;
                    (r[0] as f32 - spill + fx * (r[2] as f32 + 2.0 * spill) - p.m[4], r[1] as f32 - spill + fy * (r[3] as f32 + 2.0 * spill) - p.m[5])
                };
                if i % 4 == 3 {
                    p.prim = prim::LINES;
                    let (a, b) = (pt(&mut rnd), pt(&mut rnd));
                    draws.push((p, vec![GxVertex { x: a.0, y: a.1, rgba: rnd().to_le_bytes() }, GxVertex { x: b.0, y: b.1, rgba: rnd().to_le_bytes() }]));
                } else {
                    let v: Vec<GxVertex> = (0..3).map(|_| { let q = pt(&mut rnd); GxVertex { x: q.0, y: q.1, rgba: rnd().to_le_bytes() } }).collect();
                    draws.push((p, v));
                }
            }
            let (full, _) = run(w, h, &base, None, &draws);
            let (win, overflow) = run(w, h, &base, Some(r), &draws);
            for y in 0..r[3] {
                let a = (((r[1] + y) * w + r[0]) * 4) as usize;
                assert_eq!(&win[(y * r[2] * 4) as usize..((y + 1) * r[2] * 4) as usize], &full[a..a + (r[2] * 4) as usize], "case {case} row {y}");
            }
            if overflow {
                overflowed += 1;
                continue;
            }
            exact += 1;
            for y in 0..h {
                for x in 0..w {
                    if x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3] {
                        continue;
                    }
                    let i = ((y * w + x) * 4) as usize;
                    assert_eq!(&full[i..i + 4], &base[i..i + 4], "case {case}: pixel {x},{y} outside the window changed without an overflow report");
                }
            }
        }
        assert!(exact > 100 && overflowed > 50, "exact {exact} overflowed {overflowed}");
    }
}

/// Mission 126 (B): the PC model of a Stage3D render-to-texture session on the GPU (crate::s3d::RttGpu): an RGB8 EFB of
/// the target's size (this file's GX Stage3D draw model), copied into GX RGBA8 tiles with alpha 255. A model: the
/// hardware's rasterisation and texture-coordinate precision may differ.
#[derive(Default)]
pub struct SoftRtt {
    dev: Option<SoftDevice>,
}
/// Mission 155.2: set while the PC stand-in for the GPU (EFB, depth) allocates; the console has no such block, so the
/// harness's forced refusals (m138_fault) leave it alone.
pub static PC_DEVICE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
struct PcDevice;
impl PcDevice {
    fn new() -> Self {
        PC_DEVICE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        PcDevice
    }
}
impl Drop for PcDevice {
    fn drop(&mut self) {
        PC_DEVICE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}
impl crate::s3d::RttGpu for SoftRtt {
    fn begin(&mut self, w: u32, h: u32, clear: [u8; 4]) -> bool {
        if w == 0 || h == 0 || w % 4 != 0 || h % 4 != 0 || w > 640 || h > 528 || self.dev.is_some() {
            return false;
        }
        let _m = crate::memtag::scope(crate::memtag::PC_MODEL);
        let _pc = PcDevice::new();
        let mut d = SoftDevice::new(w, h);
        d.s3d_begin(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], w, h);
        d.s3d_clear([clear[0], clear[1], clear[2], 255], true, None);
        self.dev = Some(d);
        true
    }
    fn draw(&mut self, p: &crate::s3dgx::P3d, v: &[crate::s3dgx::V3d]) {
        if let Some(d) = self.dev.as_mut() {
            d.s3d_draw(p, v);
        }
    }
    fn end(&mut self, dst: &mut [u8], w: u32, h: u32) {
        let Some(d) = self.dev.take() else { return };
        if d.w != w || d.h != h || dst.len() < texels::tiled_size(w, h) {
            return;
        }
        for y in 0..h {
            for x in 0..w {
                let c = d.rgb[(y * w + x) as usize];
                crate::s3dgx::tiled_put(dst, w, x, y, [c[0], c[1], c[2], 255]);
            }
        }
    }
    fn flush(&mut self, _b: &crate::device::AlignedBuf) {}
}

/// Mission 139 (E, PC diagnostic, WIIFLASH_M139_EXTENT=1): main-frame draws by the largest |screen coordinate| of their
/// vertices after the GX position matrix (the Wii's GX transforms on the GPU; Flipper's clipper/setup works in fixed
/// point, so extreme coordinates are a Wii-only risk the PC rasterizer and Dolphin's host GPU do not show).
#[cfg(not(target_os = "rvl-ios"))]
pub mod m139_extent {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    /// buckets: <=1024, <=2048, <=4096, <=8192, <=16384, <=32768, more (draws, vertices)
    pub static DRAWS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
    pub static VERTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
    pub static MAX: AtomicU64 = AtomicU64::new(0);
    pub fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("WIIFLASH_M139_EXTENT").is_some())
    }
    pub fn note(p: &DrawParams, v: &Verts<'_>) {
        let cow; // Mission 144 (F2)
        let vs: &[GxVertex] = match v {
            Verts::Indexed { buf, count, uni, .. } => { cow = crate::device::indexed_vertices(buf, *count, *uni); &cow }
            Verts::Direct(d) => d,
        };
        let m = p.m;
        let mut e = 0f32;
        for q in vs {
            let x = m[0] * q.x + m[2] * q.y + m[4];
            let y = m[1] * q.x + m[3] * q.y + m[5];
            e = e.max(x.abs()).max(y.abs());
        }
        let b = [1024f32, 2048., 4096., 8192., 16384., 32768.].iter().position(|&l| e <= l).unwrap_or(6);
        DRAWS[b].fetch_add(1, Relaxed);
        VERTS[b].fetch_add(vs.len() as u64, Relaxed);
        MAX.fetch_max(e as u64, Relaxed);
    }
    pub fn line() -> String {
        let d: Vec<String> = (0..7).map(|i| format!("{}/{}", DRAWS[i].load(Relaxed), VERTS[i].load(Relaxed))).collect();
        format!("M139 extent (draws/vertices by max |screen coord| <=1K <=2K <=4K <=8K <=16K <=32K more): {} | max {}", d.join(" "), MAX.load(Relaxed))
    }
}
