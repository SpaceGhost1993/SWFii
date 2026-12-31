//! CPU implementations of the common Flash filters (Mission #6), applied to
//! premultiplied RGBA buffers (row-major, w*h*4) for cacheAsBitmap/filter
//! caches and BitmapData.applyFilter. The Wii GPU has no programmable shaders;
//! these run on the CPU with O(pixels x passes) separable box blurs.
//! Supported: Blur, Glow (outer/inner/knockout), DropShadow (as an offset
//! glow, like Ruffle), ColorMatrix. Others return false (reported by the caller).
use ruffle_render::filters::Filter;
use swf::GlowFilter;

/// Flash box-blur half width for a blur amount (Flash treats 0..1 as no blur).
fn radius(blur: f32) -> usize {
    if blur <= 1.0 { 0 } else { ((blur - 1.0) / 2.0).round().max(0.0) as usize }
}

/// One horizontal box-blur pass over `channels` interleaved channels (stride 4).
fn box_h(buf: &mut [u8], tmp: &mut Vec<u8>, w: usize, h: usize, r: usize, chans: std::ops::Range<usize>) {
    if r == 0 || w == 0 {
        return;
    }
    let n = (2 * r + 1) as u32;
    tmp.resize(w * 4, 0);
    for y in 0..h {
        let row = &mut buf[y * w * 4..(y + 1) * w * 4];
        tmp.copy_from_slice(row);
        for c in chans.clone() {
            let px = |x: isize| -> u32 { if x < 0 || x >= w as isize { 0 } else { tmp[x as usize * 4 + c] as u32 } };
            let mut sum: u32 = (-(r as isize)..=r as isize).map(px).sum();
            for x in 0..w {
                row[x * 4 + c] = ((sum + n / 2) / n) as u8;
                sum += px(x as isize + r as isize + 1);
                sum -= px(x as isize - r as isize);
            }
        }
    }
}

fn box_v(buf: &mut [u8], tmp: &mut Vec<u8>, w: usize, h: usize, r: usize, chans: std::ops::Range<usize>) {
    if r == 0 || h == 0 {
        return;
    }
    let n = (2 * r + 1) as u32;
    tmp.resize(h, 0);
    for x in 0..w {
        for c in chans.clone() {
            for y in 0..h {
                tmp[y] = buf[(y * w + x) * 4 + c];
            }
            let px = |y: isize| -> u32 { if y < 0 || y >= h as isize { 0 } else { tmp[y as usize] as u32 } };
            let mut sum: u32 = (-(r as isize)..=r as isize).map(px).sum();
            for y in 0..h {
                buf[(y * w + x) * 4 + c] = ((sum + n / 2) / n) as u8;
                sum += px(y as isize + r as isize + 1);
                sum -= px(y as isize - r as isize);
            }
        }
    }
}

/// Mission 50: exact division of a box sum by the window size n without a hardware divide (`divw` costs
/// 19-37 cycles on the Wii's 750CL; the passes divide once per byte). With m = ceil(2^32 / n), (x * m) >> 32 equals
/// x / n for every x with x * n < 2^32. Box sums are at most 255 * n plus n / 2, so this holds for all n < 4096;
/// larger windows use the divide. n >= 3 here (r >= 1), so m fits in 32 bits (mulhwu on the Wii).
#[derive(Clone, Copy)]
struct Div {
    n: u32,
    m: u32,
}
impl Div {
    fn new(n: u32) -> Self {
        let m = if (3..4096).contains(&n) { (((1u64 << 32) + n as u64 - 1) / n as u64) as u32 } else { 0 };
        Div { n, m }
    }
    #[inline(always)]
    fn div(self, x: u32) -> u32 {
        if self.m != 0 { ((x as u64 * self.m as u64) >> 32) as u32 } else { x / self.n }
    }
}

/// Mission 50: the same horizontal pass as `box_h` (same integer sums and rounding, so the same bytes) without the
/// per-sample bounds-checked closure: the window's edges are handled by explicit index tests.
fn box_h_fast(buf: &mut [u8], tmp: &mut Vec<u8>, w: usize, h: usize, r: usize, chans: std::ops::Range<usize>) {
    if r == 0 || w == 0 {
        return;
    }
    let n = (2 * r + 1) as u32;
    let half = n / 2;
    let d = Div::new(n);
    tmp.resize(w * 4, 0);
    for y in 0..h {
        let row = &mut buf[y * w * 4..(y + 1) * w * 4];
        tmp.copy_from_slice(row);
        for c in chans.clone() {
            // sum of px(-r..=r): positions below 0 are 0, positions from w on are 0
            let mut sum: u32 = 0;
            for x in 0..=r.min(w - 1) {
                sum += tmp[x * 4 + c] as u32;
            }
            for x in 0..w {
                row[x * 4 + c] = d.div(sum + half) as u8;
                let add = x + r + 1;
                if add < w {
                    sum += tmp[add * 4 + c] as u32;
                }
                if x >= r {
                    sum -= tmp[(x - r) * 4 + c] as u32;
                }
            }
        }
    }
}

/// Mission 50: the same vertical pass as `box_v` (same integer sums and rounding, so the same bytes), walking the
/// image row by row instead of column by column. One running sum per (column, channel); row y is written once its
/// sum is final; the original bytes of the rows still needed for subtraction (y-r .. y) are kept in a ring of r+1
/// rows, because the pass works in place. Row-major access fits the Wii's small caches.
/// Returns false, leaving `buf` untouched, when its working memory cannot be allocated (the caller then runs `box_v`,
/// which needs only h bytes): on the Wii a failed allocation would otherwise abort the player.
fn box_v_fast(buf: &mut [u8], sums: &mut Vec<u32>, ring: &mut Vec<u8>, w: usize, h: usize, r: usize, chans: std::ops::Range<usize>) -> bool {
    if r == 0 || h == 0 || w == 0 {
        return true;
    }
    let n = (2 * r + 1) as u32;
    let half = n / 2;
    let d = Div::new(n);
    let stride = w * 4;
    let ring_need = if r < h { (r + 1) * stride } else { 0 };
    sums.clear();
    ring.clear();
    if sums.try_reserve_exact(stride).is_err() || ring.try_reserve_exact(ring_need).is_err() {
        return false;
    }
    sums.resize(stride, 0);
    for y in 0..=r.min(h - 1) {
        let row = &buf[y * stride..(y + 1) * stride];
        for x in 0..w {
            for c in chans.clone() {
                sums[x * 4 + c] += row[x * 4 + c] as u32;
            }
        }
    }
    // Subtraction starts at y = r, which only happens when r < h; then the ring needs r + 1 rows.
    let ring_rows = if r < h { r + 1 } else { 0 };
    ring.resize(ring_need, 0); // capacity reserved above: no allocation here
    // Byte offsets of the channels taking part: all bytes (step 1) or one channel at a time (step 4).
    let all = chans.start == 0 && chans.end >= 4;
    let groups: Vec<(usize, usize)> = if all { vec![(0, 1)] } else { chans.clone().map(|c| (c, 4)).collect() };
    for y in 0..h {
        if ring_rows > 0 {
            let slot = (y % ring_rows) * stride;
            ring[slot..slot + stride].copy_from_slice(&buf[y * stride..(y + 1) * stride]);
        }
        let add = y + r + 1;
        // Row y (written) and row y + r + 1 (read: not written yet, so still the original bytes).
        let (head, tail) = buf.split_at_mut((y + 1) * stride);
        let row = &mut head[y * stride..];
        let add_row = if add < h { Some(&tail[(add - y - 1) * stride..(add - y) * stride]) } else { None };
        let sub_row = if y >= r { let s = ((y - r) % ring_rows) * stride; Some(&ring[s..s + stride]) } else { None };
        for &(off, step) in &groups {
            // out = sum / n first, then sum += new row, sum -= old row: the order of the M49 pass
            let mut i = off;
            match (add_row, sub_row) {
                (Some(a), Some(o)) => while i < stride {
                    row[i] = d.div(sums[i] + half) as u8;
                    sums[i] = sums[i] + a[i] as u32 - o[i] as u32;
                    i += step;
                },
                (Some(a), None) => while i < stride {
                    row[i] = d.div(sums[i] + half) as u8;
                    sums[i] += a[i] as u32;
                    i += step;
                },
                (None, Some(o)) => while i < stride {
                    row[i] = d.div(sums[i] + half) as u8;
                    sums[i] -= o[i] as u32;
                    i += step;
                },
                (None, None) => while i < stride {
                    row[i] = d.div(sums[i] + half) as u8;
                    i += step;
                },
            }
        }
    }
    true
}

/// Mission 50: on by default; off = exactly the M49 passes (`box_h` / `box_v`), for A/B runs.
pub static M50_FAST_BLUR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn blur(buf: &mut [u8], w: u32, h: u32, bx: f32, by: f32, passes: u8, chans: std::ops::Range<usize>) {
    let (w, h) = (w as usize, h as usize);
    let (rx, ry) = (radius(bx), radius(by));
    let mut tmp = Vec::new();
    if M50_FAST_BLUR.load(std::sync::atomic::Ordering::Relaxed) {
        let (mut sums, mut ring) = (Vec::new(), Vec::new());
        for _ in 0..passes.clamp(1, 15) {
            box_h_fast(buf, &mut tmp, w, h, rx, chans.clone());
            if !box_v_fast(buf, &mut sums, &mut ring, w, h, ry, chans.clone()) {
                (sums, ring) = (Vec::new(), Vec::new()); // free before the fallback
                box_v(buf, &mut tmp, w, h, ry, chans.clone());
            }
        }
        return;
    }
    for _ in 0..passes.clamp(1, 15) {
        box_h(buf, &mut tmp, w, h, rx, chans.clone());
        box_v(buf, &mut tmp, w, h, ry, chans.clone());
    }
}

/// Mission 92: glow/drop-shadow filters not applied because their working memory was refused (instead of the M91
/// abort), and the switch (false = M91: the M50 code allocates its 4-byte-per-pixel plane infallibly).
pub static M92_FILTER_MEM_SKIPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M92_FILTER_MEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Glow / drop shadow. (dx, dy): shadow offset in pixels (0 for a glow). Mission 92: false (buf untouched) when its
/// working memory is refused and M92_FILTER_MEM is on.
pub fn glow(buf: &mut [u8], w: u32, h: u32, g: &GlowFilter, dx: i32, dy: i32) -> bool {
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu;
    let inner = g.is_inner();
    // alpha source (shifted by the offset), inverted for inner glows; kept in channel 3
    let mut a: Vec<u8> = Vec::new();
    if M92_FILTER_MEM.load(std::sync::atomic::Ordering::Relaxed) {
        if a.try_reserve_exact(n * 4).is_err() {
            M92_FILTER_MEM_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return false;
        }
    }
    a.resize(n * 4, 0);
    for y in 0..hu as i32 {
        for x in 0..wu as i32 {
            let (sx, sy) = (x - dx, y - dy);
            let v = if sx >= 0 && sy >= 0 && sx < w as i32 && sy < h as i32 {
                buf[(sy as usize * wu + sx as usize) * 4 + 3]
            } else {
                0
            };
            a[(y as usize * wu + x as usize) * 4 + 3] = if inner { 255 - v } else { v };
        }
    }
    blur(&mut a, w, h, g.blur_x.to_f32(), g.blur_y.to_f32(), g.num_passes(), 3..4);
    let strength = g.strength.to_f32().max(0.0);
    let c = g.color;
    let composite = g.composite_source();
    let knockout = g.is_knockout();
    for i in 0..n {
        let src = [buf[i * 4], buf[i * 4 + 1], buf[i * 4 + 2], buf[i * 4 + 3]];
        let sa = src[3] as u32;
        let mut ga = ((a[i * 4 + 3] as f32 * strength).min(255.0) as u32) * c.a as u32 / 255;
        if inner {
            ga = ga * sa / 255; // inner glow only where the object is
        }
        let glow = [c.r as u32 * ga / 255, c.g as u32 * ga / 255, c.b as u32 * ga / 255, ga];
        let out: [u32; 4] = if inner {
            if knockout || !composite {
                glow
            } else {
                // glow atop the source: alpha stays the source's
                let k = 255 - ga;
                [glow[0] + src[0] as u32 * k / 255, glow[1] + src[1] as u32 * k / 255, glow[2] + src[2] as u32 * k / 255, sa]
            }
        } else if knockout {
            let k = 255 - sa;
            [glow[0] * k / 255, glow[1] * k / 255, glow[2] * k / 255, glow[3] * k / 255]
        } else if composite {
            // source over glow
            let k = 255 - sa;
            [0, 1, 2, 3].map(|j| src[j] as u32 + glow[j] * k / 255)
        } else {
            glow // drop shadow with hideObject
        };
        for j in 0..4 {
            buf[i * 4 + j] = out[j].min(255) as u8;
        }
    }
    true
}

/// Mission 104: the exact fast ColorMatrix (m104-cache-off.txt = the M103 loop below).
pub static M104_CMATRIX_FAST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 104: `x.round() as u8` without the libm call (Broadway has no round instruction): for x >= 0, x + 0.5 is exact
/// in f64 and truncation is floor, so this is round-half-away-from-zero, exactly newlib's roundf (sf_round.c, the Wii's
/// libm; exhaustive test against a port of it below); NaN and -0.0 give 0 both ways. The PC harness's libm (MinGW
/// roundf = floor(x + 0.5f) in f32) rounds one value differently, 0x3effffff (the largest f32 below 0.5) up to 1: the
/// PC build keeps that platform result so PC comparisons stay byte-identical (exhaustive test against x.round()).
#[inline(always)]
fn m104_round_u8(x: f32) -> u8 {
    #[cfg(not(target_os = "rvl-ios"))]
    if x.to_bits() == 0x3eff_ffff {
        return x.round() as u8;
    }
    m104_round_u8_exact(x)
}

#[inline(always)]
fn m104_round_u8_exact(x: f32) -> u8 {
    ((x as f64) + 0.5) as u8
}

/// Mission 104: one pixel of `color_matrix` (the same operations in the same order; only the rounding call differs).
#[inline(always)]
fn m104_cm_px(px: [u8; 4], m: &[f32; 20]) -> [u8; 4] {
    let a = px[3] as f32;
    let un = |v: u8| if a > 0.0 { v as f32 * 255.0 / a } else { 0.0 };
    let (r, g, b) = (un(px[0]), un(px[1]), un(px[2]));
    let row = |k: usize| (m[k] * r + m[k + 1] * g + m[k + 2] * b + m[k + 3] * a + m[k + 4]).clamp(0.0, 255.0);
    let (nr, ng, nb, na) = (row(0), row(5), row(10), row(15));
    [m104_round_u8(nr * na / 255.0), m104_round_u8(ng * na / 255.0), m104_round_u8(nb * na / 255.0), m104_round_u8(na)]
}

pub fn color_matrix(buf: &mut [u8], m: &[f32; 20]) {
    if M104_CMATRIX_FAST.load(std::sync::atomic::Ordering::Relaxed) {
        // the result is a pure function of the pixel: runs of identical pixels (transparent padding, flat colour) are
        // computed once
        let (mut last_in, mut last_out) = ([0u8; 4], m104_cm_px([0; 4], m));
        for px in buf.chunks_exact_mut(4) {
            let v = [px[0], px[1], px[2], px[3]];
            if v != last_in {
                last_in = v;
                last_out = m104_cm_px(v, m);
            }
            px.copy_from_slice(&last_out);
        }
        return;
    }
    for px in buf.chunks_exact_mut(4) {
        let a = px[3] as f32;
        let un = |v: u8| if a > 0.0 { v as f32 * 255.0 / a } else { 0.0 };
        let (r, g, b) = (un(px[0]), un(px[1]), un(px[2]));
        let row = |k: usize| (m[k] * r + m[k + 1] * g + m[k + 2] * b + m[k + 3] * a + m[k + 4]).clamp(0.0, 255.0);
        let (nr, ng, nb, na) = (row(0), row(5), row(10), row(15));
        px[3] = na.round() as u8;
        px[0] = (nr * na / 255.0).round() as u8;
        px[1] = (ng * na / 255.0).round() as u8;
        px[2] = (nb * na / 255.0).round() as u8;
    }
}

/// Applies a filter in place; false if this filter type is not implemented.
pub fn apply(buf: &mut [u8], w: u32, h: u32, f: &Filter) -> bool {
    match f {
        Filter::BlurFilter(b) => {
            blur(buf, w, h, b.blur_x.to_f32(), b.blur_y.to_f32(), b.num_passes(), 0..4);
            true
        }
        Filter::GlowFilter(g) => glow(buf, w, h, g, 0, 0),
        Filter::DropShadowFilter(d) => {
            let ang = d.angle.to_f32();
            let dist = d.distance.to_f32();
            let (dx, dy) = ((ang.cos() * dist).round() as i32, (ang.sin() * dist).round() as i32);
            glow(buf, w, h, &d.inner_glow_filter(), dx, dy)
        }
        Filter::ColorMatrixFilter(c) => {
            let t = std::time::Instant::now();
            color_matrix(buf, &c.matrix);
            crate::backend::m104s::add(crate::backend::m104s::CMATRIX, 1);
            crate::backend::m104s::add(crate::backend::m104s::CMATRIX_US, t.elapsed().as_micros() as u64);
            true
        }
        _ => false,
    }
}

pub fn supported(f: &Filter) -> bool {
    matches!(
        f,
        Filter::BlurFilter(_) | Filter::GlowFilter(_) | Filter::DropShadowFilter(_) | Filter::ColorMatrixFilter(_)
    )
}

// ===================================================================================================================
// Mission 61: faster blur and glow, same bytes as the M50 passes.
//
// What is the same: every output byte is the M50 (= M49) box sum of the same window, with zeros outside the image, the
// same `+ n/2` rounding and the same exact division; the passes run in the same order (H then V, `passes` times).
// What changes:
// - Zero skipping. A box sum over a window that holds only zero bytes is 0, so rows and columns of the image that are
//   all zero and lie farther than r from any non-zero pixel are left as they are (they are already 0). The H pass
//   finds each row's non-zero pixel span and processes only [first - r, last + r); the V pass processes only the
//   columns and rows that the H output can reach. Inside the processed rectangle the zero padding of the image edge
//   and the skipped zero pixels are the same value, so the sums are identical.
// - Branch-free loops over all channels of a pixel at once (no per-sample edge tests or index bounds checks), the
//   window kept in a zero-padded row copy.
// - The V pass keeps 16-bit column sums (a window sum is at most 255 * n <= 65,025 for r <= 127; the capability check
//   refuses larger radii) and a ring of only the active columns.
// - Glow / drop shadow: the alpha source is a one-byte plane (w*h bytes instead of the w*h*4 image), and the strength
//   factor is a 256-entry table of exactly the M50 expression (no float work per pixel).
// Fallback: any case the M61 code does not handle (radius > 127, a failed working-memory request, channel subsets)
// returns false before the image is changed and the caller runs the M50 code. Switch: M61_FILTERS (Wii:
// SD:/wiiflash/m61-off.txt, PC: WIIFLASH_M61_OFF=1) = exactly the M60 filter path.
// ===================================================================================================================

/// Mission 61: on by default; off = the M60 filter path (M50 passes, RGBA glow image).
pub static M61_FILTERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 61 counters (cumulative; the recorder takes differences). Indexes into `M61_C`.
pub mod m61c {
    pub const BLUR_OPT: usize = 0; // BlurFilter applications done by the M61 code
    pub const BLUR_FALLBACK: usize = 1; // BlurFilter applications done by the M60 code (switch off or capability refused)
    pub const GLOW_OPT: usize = 2; // Glow/DropShadow by the M61 code
    pub const GLOW_FALLBACK: usize = 3; // Glow/DropShadow by the M60 code
    pub const H_US: usize = 4; // M61 horizontal passes, microseconds
    pub const V_US: usize = 5; // M61 vertical passes
    pub const GLOW_US: usize = 6; // M61 glow plane fill + composite (blur of the plane counted in H/V)
    pub const UNTILE_US: usize = 7; // texel -> row conversion before filters (both paths, measured by the backend)
    pub const TILE_US: usize = 8; // row -> texel conversion after filters (both paths)
    pub const PX_IN: usize = 9; // pixels handed to M61 blur passes (w*h per H or V pass)
    pub const PX_DONE: usize = 10; // pixels the M61 passes really processed (the rest was skipped as zero)
    pub const SCRATCH_PEAK: usize = 11; // largest M61 working memory of one filter, bytes
    pub const ALLOCS: usize = 12; // M61 working-memory requests
    pub const ALLOC_BYTES: usize = 13; // bytes requested by them
    pub const FILTER_US: usize = 14; // all filter time (both paths), microseconds
    pub const OTHER_FALLBACK: usize = 15; // other filter types (ColorMatrix etc.) run by the M60 code
    pub const FUSED: usize = 16; // BlurFilter caches done by the fused tiled blur (counted in BLUR_OPT too)
    pub const FUSED_US: usize = 17; // whole fused calls (untile + blur + tile), microseconds
    pub const FUSED_UH_US: usize = 18; // of it: untile fused with the first horizontal pass
    pub const N: usize = 19;
}
#[allow(clippy::declare_interior_mutable_const)]
// 32-bit counters (the Wii's PowerPC has no 64-bit atomics); they wrap, and readers take wrapping differences.
const M61_ZERO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M61_C: [std::sync::atomic::AtomicU32; m61c::N] = [M61_ZERO; m61c::N];
#[inline]
pub fn m61_add(i: usize, v: u64) {
    M61_C[i].fetch_add(v as u32, std::sync::atomic::Ordering::Relaxed);
}
#[inline]
pub fn m61_get(i: usize) -> u64 {
    M61_C[i].load(std::sync::atomic::Ordering::Relaxed) as u64
}
/// Difference of two readings of a wrapping 32-bit counter.
#[inline]
pub fn m61_diff(after: u64, before: u64) -> u64 {
    (after as u32).wrapping_sub(before as u32) as u64
}
fn m61_note_alloc(bytes: usize) {
    m61_add(m61c::ALLOCS, 1);
    m61_add(m61c::ALLOC_BYTES, bytes as u64);
}
fn m61_note_peak(bytes: usize) {
    M61_C[m61c::SCRATCH_PEAK].fetch_max(bytes as u32, std::sync::atomic::Ordering::Relaxed);
}

/// Rows per step of the M61 vertical pass's main loop.
const M61_G: usize = 4;

/// Largest radius the M61 passes take (16-bit column sums: 255 * (2r + 1) + r < 65,536).
pub const M61_MAX_R: usize = 127;

#[inline(always)]
fn m61_nz<const B: usize>(p: &[u8]) -> bool {
    if B == 4 { u32::from_ne_bytes([p[0], p[1], p[2], p[3]]) != 0 } else { p[0] != 0 }
}

/// Rectangle [x0, x1) x [y0, y1) outside which the image is known to be all zero (pixels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

/// Mission 61 horizontal pass over rows `rect.y0..rect.y1` (rows outside are all zero) of an image with `stride` bytes
/// per row and B bytes per pixel (B = 4: all four channels; B = 1: a plane). Returns the rectangle outside which the
/// output is zero (empty when every row was zero). `tmp` must have capacity (w + 2r) * B.
fn m61_h<const B: usize>(buf: &mut [u8], stride: usize, w: usize, rows: Rect, r: usize, tmp: &mut Vec<u8>) -> Option<Rect> {
    let n = (2 * r + 1) as u32;
    let half = n / 2;
    let d = Div::new(n);
    let mut out: Option<Rect> = None;
    let mut done = 0usize;
    for y in rows.y0..rows.y1 {
        let row = &mut buf[y * stride..y * stride + w * B];
        let Some(a) = row.chunks_exact(B).position(m61_nz::<B>) else { continue };
        let b = w - row.chunks_exact(B).rev().position(m61_nz::<B>).unwrap_or(0);
        let (oa, ob) = (a.saturating_sub(r), (b + r).min(w));
        let l = ob - oa;
        done += l;
        out = Some(match out {
            None => Rect { x0: oa, x1: ob, y0: y, y1: y + 1 },
            Some(o) => Rect { x0: o.x0.min(oa), x1: o.x1.max(ob), y0: o.y0, y1: y + 1 },
        });
        if r == 0 {
            continue;
        }
        // tmp = r zero pixels, row[oa..ob], r zero pixels: position oa - r + t at index t.
        tmp.clear();
        tmp.resize(r * B, 0);
        tmp.extend_from_slice(&row[oa * B..ob * B]);
        tmp.resize((l + 2 * r) * B, 0);
        let mut s = [0u32; B];
        for p in tmp[..2 * r * B].chunks_exact(B) {
            for c in 0..B {
                s[c] += p[c] as u32;
            }
        }
        let dst = &mut row[oa * B..ob * B];
        for ((o, ad), sb) in dst.chunks_exact_mut(B).zip(tmp[2 * r * B..].chunks_exact(B)).zip(tmp.chunks_exact(B)) {
            for c in 0..B {
                s[c] += ad[c] as u32;
                o[c] = d.div(s[c] + half) as u8;
                s[c] -= sb[c] as u32;
            }
        }
    }
    m61_add(m61c::PX_IN, (w * (rows.y1 - rows.y0)) as u64);
    m61_add(m61c::PX_DONE, done as u64);
    out
}

/// Mission 61: one group step of the vertical pass for G = 4 output rows (in logical order), their added rows and their
/// subtracted rows: per byte column the four outputs in row order with the M50 sums; the column sum stays in a register.
#[inline(always)]
fn m61_v_group(p: [&mut [u8]; 4], a: [&[u8]; 4], o: [&[u8]; 4], s: &mut [u16], d: Div, half: u32) {
    let wb = s.len();
    let [p0, p1, p2, p3] = p;
    let (p0, p1, p2, p3) = (&mut p0[..wb], &mut p1[..wb], &mut p2[..wb], &mut p3[..wb]);
    let (a0, a1, a2, a3) = (&a[0][..wb], &a[1][..wb], &a[2][..wb], &a[3][..wb]);
    let (o0, o1, o2, o3) = (&o[0][..wb], &o[1][..wb], &o[2][..wb], &o[3][..wb]);
    for i in 0..wb {
        let mut v = s[i] as u32;
        p0[i] = d.div(v + half) as u8;
        v = v + a0[i] as u32 - o0[i] as u32;
        p1[i] = d.div(v + half) as u8;
        v = v + a1[i] as u32 - o1[i] as u32;
        p2[i] = d.div(v + half) as u8;
        v = v + a2[i] as u32 - o2[i] as u32;
        p3[i] = d.div(v + half) as u8;
        v = v + a3[i] as u32 - o3[i] as u32;
        s[i] = v as u16;
    }
}

/// Mission 61: one single-row step of the vertical pass (output first, then sum += added row, sum -= subtracted row).
#[inline(always)]
fn m61_v_row(row: &mut [u8], add: Option<&[u8]>, sub: Option<&[u8]>, sums: &mut [u16], d: Div, half: u32) {
    match (add, sub) {
        (Some(a), Some(o)) => {
            for (((p, s), &av), &ov) in row.iter_mut().zip(sums.iter_mut()).zip(a).zip(o) {
                let v = *s as u32;
                *p = d.div(v + half) as u8;
                *s = (v + av as u32 - ov as u32) as u16;
            }
        }
        (Some(a), None) => {
            for ((p, s), &av) in row.iter_mut().zip(sums.iter_mut()).zip(a) {
                let v = *s as u32;
                *p = d.div(v + half) as u8;
                *s = (v + av as u32) as u16;
            }
        }
        (None, Some(o)) => {
            for ((p, s), &ov) in row.iter_mut().zip(sums.iter_mut()).zip(o) {
                let v = *s as u32;
                *p = d.div(v + half) as u8;
                *s = (v - ov as u32) as u16;
            }
        }
        (None, None) => {
            for (p, s) in row.iter_mut().zip(sums.iter()) {
                *p = d.div(*s as u32 + half) as u8;
            }
        }
    }
}

/// Mission 61 vertical pass. `nz` = rectangle outside which the input is zero; the pass works on columns nz.x0..nz.x1
/// and rows nz.y0 - r .. nz.y1 + r (clamped), treating that sub-image exactly like the M50 pass treats the whole image
/// (the rows and columns left out are zero, like the image's zero padding). `sums` and `ring` come from the caller,
/// which reserved a full-width ring and sums (so nothing is allocated here). Returns the rectangle of possible non-zero
/// output.
/// DOWN = false runs the same pass from the bottom row up. The window is symmetric (rows y - r ..= y + r), so every
/// output is the same integer sum and the same byte; only the order of the work changes. Bottom-up lets the caller
/// re-tile each finished 4-row band while the rows above it are still being filtered: after every step
/// `on_done(buf, lowest finished row)` is called (bottom-up only); every processed row from that row down is final.
#[allow(clippy::too_many_arguments)]
fn m61_v<const B: usize, const DOWN: bool>(buf: &mut [u8], stride: usize, h: usize, nz: Rect, r: usize, sums: &mut Vec<u16>,
                                          ring: &mut Vec<u8>, on_done: &mut dyn FnMut(&mut [u8], usize)) -> Rect {
    let ys = nz.y0.saturating_sub(r);
    let ye = (nz.y1 + r).min(h);
    let hh = ye - ys;
    let (cb0, cb1) = (nz.x0 * B, nz.x1 * B);
    let wb = cb1 - cb0;
    let out = Rect { x0: nz.x0, x1: nz.x1, y0: ys, y1: ye };
    if r == 0 || hh == 0 || wb == 0 {
        return out;
    }
    // logical row (0 = first row of the pass) -> image row
    let phys = |l: usize| if DOWN { ys + l } else { ye - 1 - l };
    let n = (2 * r + 1) as u32;
    let half = n / 2;
    let d = Div::new(n);
    // Ring of original rows: r + G slots, so a group of G rows can be copied in before any of its rows is written while
    // the G subtracted rows (y - r .. y + G - 1 - r) are still held.
    let ring_rows = if r < hh { r + M61_G } else { 0 };
    let ring_need = ring_rows * wb;
    sums.clear();
    ring.clear();
    debug_assert!(sums.capacity() >= wb && ring.capacity() >= ring_need);
    sums.resize(wb, 0);
    ring.resize(ring_need, 0);
    for l in 0..=r.min(hh - 1) {
        let at = phys(l) * stride;
        for (s, &v) in sums.iter_mut().zip(&buf[at + cb0..at + cb1]) {
            *s += v as u16;
        }
    }
    let mut y = 0;
    while y < hh {
        // Group of G rows: every subtracted row exists (y >= r) and every added row exists (y + G - 1 + r + 1 < hh).
        if ring_rows > 0 && y >= r && y + M61_G + r < hh {
            for k in 0..M61_G {
                let at = phys(y + k) * stride + cb0;
                let slot = ((y + k) % ring_rows) * wb;
                ring[slot..slot + wb].copy_from_slice(&buf[at..at + wb]);
            }
            let bstart = if DOWN { phys(y) } else { phys(y + M61_G - 1) }; // lowest image row of the group
            let (lo, rest) = buf.split_at_mut(bstart * stride);
            let (blk, hi) = rest.split_at_mut(M61_G * stride);
            let (b0, rest) = blk.split_at_mut(stride);
            let (b1, rest) = rest.split_at_mut(stride);
            let (b2, b3) = rest.split_at_mut(stride);
            let (b0, b1, b2, b3) = (&mut b0[cb0..cb1], &mut b1[cb0..cb1], &mut b2[cb0..cb1], &mut b3[cb0..cb1]);
            let p = if DOWN { [b0, b1, b2, b3] } else { [b3, b2, b1, b0] };
            let (lo, hi): (&[u8], &[u8]) = (lo, hi);
            let ring_r: &[u8] = ring;
            // added row y + k + r + 1: inside the group (only when r < G - 1) its original is in the ring; else it is an
            // untouched image row beyond the group (below it going down, above it going up)
            let add = |k: usize| -> &[u8] {
                let l = y + k + r + 1;
                if l < y + M61_G {
                    let s = (l % ring_rows) * wb;
                    &ring_r[s..s + wb]
                } else if DOWN {
                    let o = (phys(l) - bstart - M61_G) * stride + cb0;
                    &hi[o..o + wb]
                } else {
                    let o = phys(l) * stride + cb0;
                    &lo[o..o + wb]
                }
            };
            let sub = |k: usize| -> &[u8] { let s = ((y + k - r) % ring_rows) * wb; &ring_r[s..s + wb] };
            m61_v_group(p, [add(0), add(1), add(2), add(3)], [sub(0), sub(1), sub(2), sub(3)], &mut sums[..wb], d, half);
            y += M61_G;
            if !DOWN {
                on_done(buf, phys(y - 1));
            }
            continue;
        }
        let pr = phys(y);
        let at = pr * stride + cb0;
        if ring_rows > 0 {
            let slot = (y % ring_rows) * wb;
            ring[slot..slot + wb].copy_from_slice(&buf[at..at + wb]);
        }
        let add = y + r + 1;
        let sub_row = if y >= r { let s = ((y - r) % ring_rows) * wb; Some(&ring[s..s + wb]) } else { None };
        if DOWN {
            // split at the row boundary (at most h * stride = the image's length)
            let (head, tail) = buf.split_at_mut((pr + 1) * stride);
            let add_row = if add < hh { let o = (phys(add) - pr - 1) * stride + cb0; Some(&tail[o..o + wb]) } else { None };
            m61_v_row(&mut head[at..at + wb], add_row, sub_row, &mut sums[..wb], d, half);
        } else {
            let (head, tail) = buf.split_at_mut(pr * stride);
            let add_row = if add < hh { let o = phys(add) * stride + cb0; Some(&head[o..o + wb]) } else { None };
            m61_v_row(&mut tail[cb0..cb1], add_row, sub_row, &mut sums[..wb], d, half);
        }
        y += 1;
        if !DOWN {
            on_done(buf, pr);
        }
    }
    m61_add(m61c::PX_IN, (stride / B * h) as u64);
    m61_add(m61c::PX_DONE, (hh * (nz.x1 - nz.x0)) as u64);
    out
}

/// Mission 61 capability check for a blur: radii within the 16-bit sum limit.
pub fn m61_blur_ok(bx: f32, by: f32) -> bool {
    radius(bx) <= M61_MAX_R && radius(by) <= M61_MAX_R
}

/// Mission 61 blur of an image with `stride` bytes per row, B bytes per pixel, w x h pixels: the bytes of `blur(...)`
/// with all channels (B = 4, chans 0..4) or of one channel's plane (B = 1). Returns false, with `buf` untouched, when
/// the M61 code cannot run it (radius limit, or its working memory refused; all of it is reserved before the first
/// pass); the caller then runs the M50 code.
fn m61_blur<const B: usize>(buf: &mut [u8], stride: usize, w: usize, h: usize, bx: f32, by: f32, passes: u8) -> bool {
    let (rx, ry) = (radius(bx), radius(by));
    if rx > M61_MAX_R || ry > M61_MAX_R || w == 0 || h == 0 {
        return w == 0 || h == 0;
    }
    let mut tmp: Vec<u8> = Vec::new();
    let tmp_need = (w + 2 * rx) * B;
    // Reserve the row copy and a full-width ring up front: a refusal here leaves the image untouched.
    let ring_full = if ry < h { (ry + M61_G) * w * B } else { 0 };
    let (mut sums, mut ring): (Vec<u16>, Vec<u8>) = (Vec::new(), Vec::new());
    if tmp.try_reserve_exact(tmp_need).is_err() || sums.try_reserve_exact(w * B).is_err() || ring.try_reserve_exact(ring_full).is_err() {
        return false;
    }
    m61_note_alloc(tmp_need + w * B * 2 + ring_full);
    m61_note_peak(tmp_need + w * B * 2 + ring_full);
    m61_blur_passes::<B>(buf, stride, w, h, rx, ry, passes, &mut tmp, &mut sums, &mut ring);
    true
}

/// Mission 93: the passes of `m61_blur` (unchanged code, moved), with working memory reserved by the caller: `tmp` capacity
/// >= (w + 2 rx) * B, `sums` >= w * B, `ring` >= (ry + 4) * w * B when ry < h.
#[allow(clippy::too_many_arguments)]
fn m61_blur_passes<const B: usize>(buf: &mut [u8], stride: usize, w: usize, h: usize, rx: usize, ry: usize, passes: u8,
                                   tmp: &mut Vec<u8>, sums: &mut Vec<u16>, ring: &mut Vec<u8>) {
    let mut nz = Some(Rect { x0: 0, x1: w, y0: 0, y1: h });
    for _ in 0..passes.clamp(1, 15) {
        let Some(rows) = nz else { break };
        let t = std::time::Instant::now();
        nz = m61_h::<B>(buf, stride, w, rows, rx, tmp);
        m61_add(m61c::H_US, t.elapsed().as_micros() as u64);
        let Some(z) = nz else { break }; // all zero: every later pass leaves zeros
        let t = std::time::Instant::now();
        nz = Some(m61_v::<B, true>(buf, stride, h, z, ry, sums, ring, &mut |_, _| {}));
        m61_add(m61c::V_US, t.elapsed().as_micros() as u64);
    }
}

/// Mission 61: on by default; off = the fused tiled blur is not used (the GX cache path then untiles, filters and
/// re-tiles in three whole-image steps, still with the M61 kernels). PC A/B: WIIFLASH_M61_FUSED_OFF=1.
pub static M61_FUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 61: one BlurFilter on a cache texture held in GX RGBA8 tile order (`buf.len() >= tiled_size(w, h)`), done
/// 4-row band by band so the rows are still in the CPU cache: tile row by -> image rows -> horizontal pass (top to
/// bottom, the in-place untile order); then the vertical pass bottom-up, re-tiling every band as soon as its rows are
/// final (the in-place tile order, last band first). Exactly the bytes of `untile_rgba8_in_place`, `blur(..., 0..4)`
/// and `tile_rgba8_in_place` (the vertical pass gives the same sums in either direction; tile/untile of each band are
/// the same conversions). Returns None, with `buf` untouched, when not applicable (switch off, radius limit, working
/// memory refused); Some(microseconds of the whole call, untile and tile included) when done.
pub fn m61_blur_tiled(buf: &mut [u8], w: u32, h: u32, b: &swf::BlurFilter, band: &mut Vec<u8>) -> Option<u64> {
    use crate::texels;
    use std::sync::atomic::Ordering::Relaxed;
    if !M61_FILTERS.load(Relaxed) || !M61_FUSED.load(Relaxed) || buf.len() < texels::tiled_size(w, h) || w == 0 || h == 0 {
        return None;
    }
    let (bx, by) = (b.blur_x.to_f32(), b.blur_y.to_f32());
    if !m61_blur_ok(bx, by) {
        return None;
    }
    let (rx, ry) = (radius(bx), radius(by));
    let (wu, hu) = (w as usize, h as usize);
    let tmp_need = (wu + 2 * rx) * 4;
    let ring_full = if ry < hu { (ry + M61_G) * wu * 4 } else { 0 };
    let (mut tmp, mut sums, mut ring): (Vec<u8>, Vec<u16>, Vec<u8>) = (Vec::new(), Vec::new(), Vec::new());
    if tmp.try_reserve_exact(tmp_need).is_err() || sums.try_reserve_exact(wu * 4).is_err() || ring.try_reserve_exact(ring_full).is_err() {
        return None;
    }
    m61_note_alloc(tmp_need + wu * 8 + ring_full);
    m61_note_peak(tmp_need + wu * 8 + ring_full);
    Some(m61_blur_tiled_core(buf, w, h, rx, ry, b.num_passes(), band, &mut tmp, &mut sums, &mut ring))
}

/// Mission 97: the body of `m61_blur_tiled` (unchanged code, moved) with its working memory reserved by the caller:
/// `tmp` capacity >= (w + 2 rx) * 4, `sums` >= w * 4, `ring` >= (ry + 4) * w * 4 when ry < h. Returns microseconds.
#[allow(clippy::too_many_arguments)]
fn m61_blur_tiled_core(buf: &mut [u8], w: u32, h: u32, rx: usize, ry: usize, passes: u8, band: &mut Vec<u8>, tmp: &mut Vec<u8>,
                       sums: &mut Vec<u16>, ring: &mut Vec<u8>) -> u64 {
    use crate::texels;
    let (wu, hu) = (w as usize, h as usize);
    let stride = wu * 4;
    let (mut tmp, mut sums, mut ring) = (tmp, sums, ring);
    let bands = h.div_ceil(4);
    let passes = passes.clamp(1, 15);
    // Timing: one timer pair per phase; per-band timers cost a measurable share of the work on the PC.
    let t_all = std::time::Instant::now();
    // pass 1, horizontal, fused with the untile
    let mut nz: Option<Rect> = None;
    for bi in 0..bands {
        texels::m61_untile_band_in_place(buf, w, h, bi, band);
        let y0 = bi as usize * 4;
        let rows = Rect { x0: 0, x1: wu, y0, y1: (y0 + 4).min(hu) };
        if let Some(r) = m61_h::<4>(&mut buf[..hu * stride], stride, wu, rows, rx, &mut tmp) {
            nz = Some(match nz { None => r, Some(o) => Rect { x0: o.x0.min(r.x0), x1: o.x1.max(r.x1), y0: o.y0, y1: r.y1 } });
        }
    }
    m61_add(m61c::FUSED_UH_US, t_all.elapsed().as_micros() as u64);
    // passes 2.. (whole-image passes, top-down) and the final vertical pass bottom-up with band re-tiling
    let mut next: i64 = bands as i64 - 1; // next tile row to convert (last first)
    for p in 0..passes {
        let Some(z) = nz else { break };
        if p > 0 {
            nz = m61_h::<4>(&mut buf[..hu * stride], stride, wu, z, rx, &mut tmp);
        }
        let Some(z) = nz else { break };
        if p + 1 < passes {
            nz = Some(m61_v::<4, true>(&mut buf[..hu * stride], stride, hu, z, ry, &mut sums, &mut ring, &mut |_, _| {}));
        } else {
            let mut on_done = |buf: &mut [u8], lowest: usize| {
                while next >= 0 && next as usize * 4 >= lowest {
                    texels::m61_tile_band_in_place(buf, w, h, next as u32, band);
                    next -= 1;
                }
            };
            // the callback needs the whole buffer (tile rows reach past the image rows); the pass reads only image rows
            nz = Some(m61_v::<4, false>(buf, stride, hu, z, ry, &mut sums, &mut ring, &mut on_done));
        }
    }
    // bands not yet converted (rows above the vertical pass, or no pass ran because the image is zero)
    while next >= 0 {
        texels::m61_tile_band_in_place(buf, w, h, next as u32, band);
        next -= 1;
    }
    let all = t_all.elapsed().as_micros() as u64;
    m61_add(m61c::FUSED_US, all);
    all
}

/// Mission 61 glow / drop shadow: the bytes of `glow(...)`. False (buf untouched) when the M61 code cannot run it.
fn m61_glow(buf: &mut [u8], w: u32, h: u32, g: &GlowFilter, dx: i32, dy: i32) -> bool {
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu;
    if !m61_blur_ok(g.blur_x.to_f32(), g.blur_y.to_f32()) {
        return false;
    }
    let t0 = std::time::Instant::now();
    let inner = g.is_inner();
    let mut a: Vec<u8> = Vec::new();
    if a.try_reserve_exact(n).is_err() {
        return false;
    }
    m61_note_alloc(n);
    // alpha source shifted by the offset (0 outside the image), inverted for inner glows
    let fill = if inner { 255u8 } else { 0u8 };
    a.resize(n, fill);
    for y in 0..hu as i32 {
        let sy = y - dy;
        if sy < 0 || sy >= h as i32 {
            continue;
        }
        let dst = &mut a[y as usize * wu..(y as usize + 1) * wu];
        let src = &buf[sy as usize * wu * 4..(sy as usize + 1) * wu * 4];
        // x with 0 <= x - dx < w
        let xa = dx.max(0) as usize;
        let xb = (w as i32 + dx).min(w as i32).max(0) as usize;
        if xa >= xb {
            continue;
        }
        let sa = (xa as i32 - dx) as usize;
        for (o, p) in dst[xa..xb].iter_mut().zip(src[sa * 4..].chunks_exact(4)) {
            *o = if inner { 255 - p[3] } else { p[3] };
        }
    }
    m61_add(m61c::GLOW_US, t0.elapsed().as_micros() as u64);
    if !m61_blur::<1>(&mut a, wu, wu, hu, g.blur_x.to_f32(), g.blur_y.to_f32(), g.num_passes()) {
        return false; // buf untouched
    }
    let t1 = std::time::Instant::now();
    let strength = g.strength.to_f32().max(0.0);
    let c = g.color;
    // ga before the inner-glow factor, for every plane value: exactly the M50 expression
    let mut lut = [0u32; 256];
    for (v, e) in lut.iter_mut().enumerate() {
        *e = ((v as f32 * strength).min(255.0) as u32) * c.a as u32 / 255;
    }
    let (cr, cg, cb) = (c.r as u32, c.g as u32, c.b as u32);
    let composite = g.composite_source();
    let knockout = g.is_knockout();
    let px = buf[..n * 4].chunks_exact_mut(4).zip(a.iter());
    if inner {
        if knockout || !composite {
            for (p, &av) in px {
                let ga = lut[av as usize] * p[3] as u32 / 255;
                p[0] = (cr * ga / 255).min(255) as u8;
                p[1] = (cg * ga / 255).min(255) as u8;
                p[2] = (cb * ga / 255).min(255) as u8;
                p[3] = ga.min(255) as u8;
            }
        } else {
            for (p, &av) in px {
                let sa = p[3] as u32;
                let ga = lut[av as usize] * sa / 255;
                let k = 255 - ga;
                p[0] = (cr * ga / 255 + p[0] as u32 * k / 255).min(255) as u8;
                p[1] = (cg * ga / 255 + p[1] as u32 * k / 255).min(255) as u8;
                p[2] = (cb * ga / 255 + p[2] as u32 * k / 255).min(255) as u8;
                p[3] = sa as u8;
            }
        }
    } else if knockout {
        for (p, &av) in px {
            let ga = lut[av as usize];
            let k = 255 - p[3] as u32;
            p[0] = ((cr * ga / 255) * k / 255).min(255) as u8;
            p[1] = ((cg * ga / 255) * k / 255).min(255) as u8;
            p[2] = ((cb * ga / 255) * k / 255).min(255) as u8;
            p[3] = (ga * k / 255).min(255) as u8;
        }
    } else if composite {
        for (p, &av) in px {
            let ga = lut[av as usize];
            if ga == 0 {
                continue; // glow 0: out = src + 0
            }
            let k = 255 - p[3] as u32;
            p[0] = (p[0] as u32 + (cr * ga / 255) * k / 255).min(255) as u8;
            p[1] = (p[1] as u32 + (cg * ga / 255) * k / 255).min(255) as u8;
            p[2] = (p[2] as u32 + (cb * ga / 255) * k / 255).min(255) as u8;
            p[3] = (p[3] as u32 + ga * k / 255).min(255) as u8;
        }
    } else {
        for (p, &av) in px {
            let ga = lut[av as usize];
            p[0] = (cr * ga / 255).min(255) as u8;
            p[1] = (cg * ga / 255).min(255) as u8;
            p[2] = (cb * ga / 255).min(255) as u8;
            p[3] = ga.min(255) as u8;
        }
    }
    m61_add(m61c::GLOW_US, t1.elapsed().as_micros() as u64);
    true
}

/// Mission 61: `apply` with the M61 code where it applies (switch on, capability check passed), else exactly `apply`.
/// Counts which path ran and the filter time.
/// Mission 92: after m61_glow returned false: true when that was a memory refusal (its radius limit was met), so the
/// M50 code, which needs four times that memory, is not tried; the filter is then left out (counted).
fn m92_refused(g: &GlowFilter) -> bool {
    if M92_FILTER_MEM.load(std::sync::atomic::Ordering::Relaxed) && m61_blur_ok(g.blur_x.to_f32(), g.blur_y.to_f32()) {
        M92_FILTER_MEM_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return true;
    }
    false
}

// ===================================================================================================================
// Mission 93: glow / drop shadow filter lists applied in GX tile order (no untile, no re-tile).
//
// The M60/M61 cache path untiles the whole cache texture into RGBA rows, runs the filters, and tiles it again. A glow
// only reads each pixel's alpha (to build its plane) and then changes each pixel on its own (the composite), so both
// steps can address the pixel where it lies in the tiled texture: alpha = byte 2i of the block's (A,R) half, R = 2i+1,
// G and B = bytes 2i, 2i+1 of its (G,B) half, i = 4 py + px. The plane is still a row-major w x h byte image, blurred by
// the unchanged M61 passes, and every composite expression is the M61 one (that is: the M50 one). The untile/tile
// round trip leaves image texels as they are and writes zero into the padding texels of partial blocks, so the
// padding is zeroed at the end; every byte of the buffer is then the byte of the M92 path.
// Filters that are not supported (Bevel, Convolution, ...) change nothing in either path; a list made only of them
// therefore needs only the padding zeroed (M92 untiled and re-tiled the whole texture for it).
// Applies to lists of Glow / DropShadow filters within the M61 radius limit plus unsupported ones; anything else
// (Blur, ColorMatrix, a radius beyond the limit, refused working memory, switch off) returns None with `buf` untouched
// and the caller takes the M92 path. All working memory is reserved before the first byte changes.
// Switch: M93_TILED (Wii: SD:/wiiflash/m93-off.txt, PC: WIIFLASH_M93_OFF=1).
// ===================================================================================================================

/// Mission 93: on by default; off = the M92 path (untile, filters, tile) for every filtered cache render.
pub static M93_TILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 93 counters (cumulative, 32-bit wrapping). Indexes into `M93_C`.
pub mod m93c {
    pub const LISTS: usize = 0; // filter lists done in tile order (glow lists + unsupported-only lists)
    pub const NOOP_LISTS: usize = 1; // of them: lists with no supported filter (padding only)
    pub const GLOWS: usize = 2; // glow / drop-shadow filters applied in tile order
    pub const FILL_US: usize = 3; // plane fills from the tiled alpha
    pub const BLUR_US: usize = 4; // plane blurs (M61 passes)
    pub const COMP_US: usize = 5; // composites into the tiled texture
    pub const KPX: usize = 6; // pixels of the glow planes (w*h per glow), thousands
    pub const DECLINED: usize = 7; // filter lists handed back to the M92 path
    // Mission 97: why lists were declined (each declined list counts once, in the first reason met) and the BlurFilter
    // steps now done inside tile-order lists.
    pub const DECL_BLUR: usize = 8; // a BlurFilter in the list (M97 off: always; M97 on: only with a radius > 127)
    pub const DECL_CMATRIX: usize = 9; // a ColorMatrixFilter in the list
    pub const DECL_RADIUS: usize = 10; // a glow / drop shadow with a radius > 127
    pub const DECL_MEM: usize = 11; // working memory refused
    pub const M97_BLURS: usize = 12; // BlurFilter steps done in tile order (M97)
    pub const M97_BLUR_US: usize = 13; // their microseconds (untile + passes + re-tile of each step)
    pub const M97_LISTS: usize = 14; // lists that held at least one BlurFilter step (M97)
    pub const M107_NOBLUR: usize = 15; // Mission 107: glows whose blur passes were skipped (both radii 0)
    pub const N: usize = 16;
}
#[allow(clippy::declare_interior_mutable_const)]
const M93_ZERO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M93_C: [std::sync::atomic::AtomicU32; m93c::N] = [M93_ZERO; m93c::N];
#[inline]
pub fn m93_add(i: usize, v: u64) {
    M93_C[i].fetch_add(v as u32, std::sync::atomic::Ordering::Relaxed);
}
pub fn m93_get(i: usize) -> u64 {
    M93_C[i].load(std::sync::atomic::Ordering::Relaxed) as u64
}

/// Mission 93: the glow a Glow or DropShadow filter runs (`apply`'s own conversion), with its pixel offset.
fn m93_glow_of(f: &Filter) -> Option<(GlowFilter, i32, i32)> {
    match f {
        Filter::GlowFilter(g) => Some((g.clone(), 0, 0)),
        Filter::DropShadowFilter(d) => {
            let ang = d.angle.to_f32();
            let dist = d.distance.to_f32();
            let (dx, dy) = ((ang.cos() * dist).round() as i32, (ang.sin() * dist).round() as i32);
            Some((d.inner_glow_filter(), dx, dy))
        }
        _ => None,
    }
}

/// Mission 93: zero the padding texels (x >= w or y >= h) of a tiled w x h RGBA8 texture, as the M61 re-tile does.
pub fn m93_zero_padding(buf: &mut [u8], w: u32, h: u32) {
    let (wu, hu) = (w as usize, h as usize);
    let (bw, bh) = (wu.div_ceil(4), hu.div_ceil(4));
    if wu % 4 != 0 {
        let bx = bw - 1;
        for by in 0..bh {
            let blk = &mut buf[(by * bw + bx) * 64..(by * bw + bx) * 64 + 64];
            for py in 0..4 {
                for px in wu % 4..4 {
                    let i = (py * 4 + px) * 2;
                    blk[i..i + 2].fill(0);
                    blk[32 + i..32 + i + 2].fill(0);
                }
            }
        }
    }
    if hu % 4 != 0 {
        let by = bh - 1;
        for bx in 0..bw {
            let blk = &mut buf[(by * bw + bx) * 64..(by * bw + bx) * 64 + 64];
            for py in hu % 4..4 {
                blk[py * 8..py * 8 + 8].fill(0);
                blk[32 + py * 8..32 + py * 8 + 8].fill(0);
            }
        }
    }
}

/// Mission 93: the M61 glow plane (alpha shifted by dx, dy, 0 outside the image, inverted for inner glows) read from
/// the tiled texture: plane[y * w + x] = alpha(x - dx, y - dy).
fn m93_fill_plane(buf: &[u8], w: usize, h: usize, inner: bool, dx: i32, dy: i32, a: &mut Vec<u8>) {
    // Mission 107 (m107-glow-off.txt): offset planes written once (no zero fill of the whole plane first)
    if (dx != 0 || dy != 0) && M106_FILL.load(std::sync::atomic::Ordering::Relaxed)
        && M107_GLOW.load(std::sync::atomic::Ordering::Relaxed) {
        m107_fill_offset(buf, w, h, w.div_ceil(4), if inner { 255 } else { 0 }, dx, dy, a);
        return;
    }
    a.clear();
    a.resize(w * h, if inner { 255 } else { 0 });
    let inv = if inner { 255u8 } else { 0 };
    let bw = w.div_ceil(4);
    if dx == 0 && dy == 0 {
        // one tile row (4 image rows) at a time, image row by image row, 4 pixels per block
        for (by, trow) in buf[..h.div_ceil(4) * bw * 64].chunks_exact(bw * 64).enumerate() {
            for py in 0..(h - by * 4).min(4) {
                let dst = &mut a[(by * 4 + py) * w..(by * 4 + py + 1) * w];
                for (o, blk) in dst.chunks_mut(4).zip(trow.chunks_exact(64)) {
                    let s = &blk[py * 8..py * 8 + 8];
                    for (px, v) in o.iter_mut().enumerate() {
                        *v = s[px * 2] ^ inv; // 255 - v == 255 ^ v
                    }
                }
            }
        }
        return;
    }
    // Mission 106 (m106-glow-off.txt = the M93 loop below): clip the rows and columns once, then copy each destination
    // row's span straight out of its source tile row (same bytes; the M93 loop tested both bounds per pixel in i64).
    if M106_FILL.load(std::sync::atomic::Ordering::Relaxed) {
        m106_fill_offset(buf, w, h, bw, inv, dx, dy, a);
        return;
    }
    // source pixel (sx, sy) lands on (sx + dx, sy + dy) when that is inside the image
    for sy in 0..h {
        let y = sy as i64 + dy as i64;
        if y < 0 || y >= h as i64 {
            continue;
        }
        let (by, py) = (sy / 4, sy % 4);
        for sx in 0..w {
            let x = sx as i64 + dx as i64;
            if x < 0 || x >= w as i64 {
                continue;
            }
            let v = buf[(by * bw + sx / 4) * 64 + (py * 4 + sx % 4) * 2];
            a[y as usize * w + x as usize] = v ^ inv;
        }
    }
}

/// Mission 107: glow / drop-shadow steps (m107-glow-off.txt / m107-off.txt = M106), all exact (same bytes):
/// * an offset plane is written once, row by row (M106 zero-filled the whole plane, then wrote the shifted span);
/// * no blur passes when both radii are 0 (blurX/blurY <= 1: every pass is the identity; M106 still scanned each row
///   for non-zero pixels in every pass) - SSF's per-frame 348x138 HUD drop shadow has blur 1.0;
/// * the composite skips 4-pixel groups whose glow values are all 0 (the pixels stay as they are in the modes that
///   keep them) and, in the outer composite, opaque source pixels (k = 255 - 255 = 0: source unchanged).
pub static M107_GLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 107: `m106_fill_offset` writing every plane byte once (outside the shifted span: `inv`, as the fill value).
fn m107_fill_offset(buf: &[u8], w: usize, h: usize, bw: usize, inv: u8, dx: i32, dy: i32, a: &mut Vec<u8>) {
    a.clear();
    let (dxi, dyi) = (dx as i64, dy as i64);
    let (wi, hi) = (w as i64, h as i64);
    let (y0, y1) = (dyi.max(0), (hi + dyi).min(hi));
    let (x0, x1) = (dxi.max(0), (wi + dxi).min(wi));
    if y0 >= y1 || x0 >= x1 {
        a.resize(w * h, inv);
        return;
    }
    let (y0, y1, x0, x1, sx0) = (y0 as usize, y1 as usize, x0 as usize, x1 as usize, (x0 - dxi) as usize);
    a.reserve(w * h);
    a.resize(y0 * w, inv);
    for y in y0..y1 {
        let sy = (y as i64 - dyi) as usize;
        let (by, py) = (sy / 4, sy % 4);
        let trow = &buf[by * bw * 64..(by + 1) * bw * 64];
        a.resize(a.len() + x0, inv);
        a.extend((sx0..sx0 + (x1 - x0)).map(|sx| trow[(sx >> 2) * 64 + (py * 4 + (sx & 3)) * 2] ^ inv));
        a.resize(a.len() + (w - x1), inv);
    }
    a.resize(w * h, inv);
}

/// Mission 106: offset glows / drop shadows fill the plane by clipped row spans (m106-glow-off.txt / m106-off.txt = M93).
pub static M106_FILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 106: the offset branch of `m93_fill_plane` (dx or dy != 0): destination (x, y) = source (x - dx, y - dy) for
/// every destination inside the image whose source is inside the image; the rest keeps the `resize` fill value.
fn m106_fill_offset(buf: &[u8], w: usize, h: usize, bw: usize, inv: u8, dx: i32, dy: i32, a: &mut [u8]) {
    let (dx, dy) = (dx as i64, dy as i64);
    let (wi, hi) = (w as i64, h as i64);
    let (y0, y1) = (dy.max(0), (hi + dy).min(hi));
    let (x0, x1) = (dx.max(0), (wi + dx).min(wi));
    if y0 >= y1 || x0 >= x1 {
        return;
    }
    let (x0, x1, sx0) = (x0 as usize, x1 as usize, (x0 - dx) as usize);
    for y in y0 as usize..y1 as usize {
        let sy = (y as i64 - dy) as usize;
        let (by, py) = (sy / 4, sy % 4);
        let trow = &buf[by * bw * 64..(by + 1) * bw * 64];
        let dst = &mut a[y * w + x0..y * w + x1];
        let mut sx = sx0;
        for o in dst.iter_mut() {
            *o = trow[(sx >> 2) * 64 + (py * 4 + (sx & 3)) * 2] ^ inv;
            sx += 1;
        }
    }
}

/// Mission 93: the M61 composite of one glow, pixel by pixel in tile order. MODE: 0 inner knockout or hidden source,
/// 1 inner composite, 2 outer knockout, 3 outer composite, 4 outer hidden source (the five loops of `m61_glow`).
/// Mission 146 (I2): per-glow colour tables in the tile-order composite (exact; off = M145 per-pixel expressions).
/// Wii: sd:/wiiflash/m146-glowlut-off.txt, PC: WIIFLASH_M146_GLOWLUT_OFF.
pub static M146_GLOW_LUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn m93_composite<const MODE: u8>(buf: &mut [u8], w: usize, h: usize, a: &[u8], lut: &[u32; 256], c: [u32; 3]) {
    let [cr, cg, cb] = c;
    let bw = w.div_ceil(4);
    // Mission 107: plane values <= zl give glow 0 (lut is non-decreasing: (v * strength).min(255) * alpha / 255); in
    // modes 1 and 3 such pixels are left unchanged, so a whole 4-pixel group of them is skipped. Mode 3 (outer
    // composite) also leaves opaque source pixels unchanged (k = 0).
    let m107 = M107_GLOW.load(std::sync::atomic::Ordering::Relaxed) && (MODE == 1 || MODE == 3);
    let zl = lut.iter().take_while(|&&v| v == 0).count() as i32 - 1;
    // Mission 146 (I2): in modes 2-4 the glow alpha depends on the plane value only, so each channel's c * ga / 255 is
    // a 256-entry table (the same integer expression, computed once per glow instead of per pixel)
    let m146 = MODE >= 2 && M146_GLOW_LUT.load(std::sync::atomic::Ordering::Relaxed);
    let mut cl = [[0u32; 256]; 3];
    if m146 {
        for v in 0..256 {
            let ga = lut[v];
            cl[0][v] = cr * ga / 255;
            cl[1][v] = cg * ga / 255;
            cl[2][v] = cb * ga / 255;
        }
    }
    // one tile row at a time, image row by image row: the row's plane values against its 4-pixel slices of the blocks
    for (by, trow) in buf[..h.div_ceil(4) * bw * 64].chunks_exact_mut(bw * 64).enumerate() {
        for py in 0..(h - by * 4).min(4) {
            let prow = &a[(by * 4 + py) * w..(by * 4 + py + 1) * w];
            for (pq, blk) in prow.chunks(4).zip(trow.chunks_exact_mut(64)) {
                if m107 && pq.iter().all(|&v| v as i32 <= zl) {
                    continue;
                }
                let (ar, gb) = blk.split_at_mut(32);
                let (ar, gb) = (&mut ar[py * 8..py * 8 + 8], &mut gb[py * 8..py * 8 + 8]);
                for (px, &av) in pq.iter().enumerate() {
                    let i = px * 2;
                    let (pa, pr, pg, pb) = (ar[i] as u32, ar[i + 1] as u32, gb[i] as u32, gb[i + 1] as u32);
                    let (nr, ng, nb, na);
                    match MODE {
                        0 => {
                            let ga = lut[av as usize] * pa / 255;
                            nr = (cr * ga / 255).min(255);
                            ng = (cg * ga / 255).min(255);
                            nb = (cb * ga / 255).min(255);
                            na = ga.min(255);
                        }
                        1 => {
                            let ga = lut[av as usize] * pa / 255;
                            if ga == 0 {
                                continue; // k = 255: every channel p * 255 / 255 = p, alpha kept
                            }
                            let k = 255 - ga;
                            nr = (cr * ga / 255 + pr * k / 255).min(255);
                            ng = (cg * ga / 255 + pg * k / 255).min(255);
                            nb = (cb * ga / 255 + pb * k / 255).min(255);
                            na = pa;
                        }
                        2 if m146 => {
                            let ga = lut[av as usize];
                            let k = 255 - pa;
                            nr = (cl[0][av as usize] * k / 255).min(255);
                            ng = (cl[1][av as usize] * k / 255).min(255);
                            nb = (cl[2][av as usize] * k / 255).min(255);
                            na = (ga * k / 255).min(255);
                        }
                        3 if m146 => {
                            let ga = lut[av as usize];
                            if ga == 0 || (m107 && pa == 255) {
                                continue;
                            }
                            let k = 255 - pa;
                            nr = (pr + cl[0][av as usize] * k / 255).min(255);
                            ng = (pg + cl[1][av as usize] * k / 255).min(255);
                            nb = (pb + cl[2][av as usize] * k / 255).min(255);
                            na = (pa + ga * k / 255).min(255);
                        }
                        4 if m146 => {
                            let ga = lut[av as usize];
                            nr = cl[0][av as usize].min(255);
                            ng = cl[1][av as usize].min(255);
                            nb = cl[2][av as usize].min(255);
                            na = ga.min(255);
                        }
                        2 => {
                            let ga = lut[av as usize];
                            let k = 255 - pa;
                            nr = ((cr * ga / 255) * k / 255).min(255);
                            ng = ((cg * ga / 255) * k / 255).min(255);
                            nb = ((cb * ga / 255) * k / 255).min(255);
                            na = (ga * k / 255).min(255);
                        }
                        3 => {
                            let ga = lut[av as usize];
                            if ga == 0 || (m107 && pa == 255) {
                                continue; // glow 0: out = src + 0; opaque source (Mission 107): k = 0, out = src
                            }
                            let k = 255 - pa;
                            nr = (pr + (cr * ga / 255) * k / 255).min(255);
                            ng = (pg + (cg * ga / 255) * k / 255).min(255);
                            nb = (pb + (cb * ga / 255) * k / 255).min(255);
                            na = (pa + ga * k / 255).min(255);
                        }
                        _ => {
                            let ga = lut[av as usize];
                            nr = (cr * ga / 255).min(255);
                            ng = (cg * ga / 255).min(255);
                            nb = (cb * ga / 255).min(255);
                            na = ga.min(255);
                        }
                    }
                    ar[i] = na as u8;
                    ar[i + 1] = nr as u8;
                    gb[i] = ng as u8;
                    gb[i + 1] = nb as u8;
                }
            }
        }
    }
}

/// Mission 93: one glow / drop shadow on the tiled texture (the loop body of `m93_filters_tiled`, moved unchanged so
/// Mission 97 lists can run it between BlurFilter steps). Working memory reserved by the caller (see there).
#[allow(clippy::too_many_arguments)]
fn m93_glow_step(buf: &mut [u8], wu: usize, hu: usize, g: &GlowFilter, dx: i32, dy: i32, a: &mut Vec<u8>, tmp: &mut Vec<u8>,
                 sums: &mut Vec<u16>, ring: &mut Vec<u8>) {
    let n = wu * hu;
    let t0 = std::time::Instant::now();
    let inner = g.is_inner();
    m93_fill_plane(buf, wu, hu, inner, dx, dy, a);
    let t1 = std::time::Instant::now();
    let (bx, by) = (g.blur_x.to_f32(), g.blur_y.to_f32());
    // Mission 107: both radii 0 = every pass is the identity (see M107_GLOW)
    if !(M107_GLOW.load(std::sync::atomic::Ordering::Relaxed) && radius(bx) == 0 && radius(by) == 0) {
        m61_blur_passes::<1>(a, wu, wu, hu, radius(bx), radius(by), g.num_passes(), tmp, sums, ring);
    } else {
        m93_add(m93c::M107_NOBLUR, 1);
    }
    let t2 = std::time::Instant::now();
    let strength = g.strength.to_f32().max(0.0);
    let c = g.color;
    let mut lut = [0u32; 256];
    for (v, e) in lut.iter_mut().enumerate() {
        *e = ((v as f32 * strength).min(255.0) as u32) * c.a as u32 / 255;
    }
    let col = [c.r as u32, c.g as u32, c.b as u32];
    match (inner, g.is_knockout(), g.composite_source()) {
        (true, true, _) | (true, false, false) => m93_composite::<0>(buf, wu, hu, a, &lut, col),
        (true, false, true) => m93_composite::<1>(buf, wu, hu, a, &lut, col),
        (false, true, _) => m93_composite::<2>(buf, wu, hu, a, &lut, col),
        (false, false, true) => m93_composite::<3>(buf, wu, hu, a, &lut, col),
        (false, false, false) => m93_composite::<4>(buf, wu, hu, a, &lut, col),
    }
    m93_add(m93c::FILL_US, (t1 - t0).as_micros() as u64);
    m93_add(m93c::BLUR_US, (t2 - t1).as_micros() as u64);
    m93_add(m93c::COMP_US, t2.elapsed().as_micros() as u64);
    m93_add(m93c::KPX, (n / 1000) as u64);
    m61_add(m61c::GLOW_OPT, 1);
}

/// Mission 97: BlurFilter steps inside tile-order lists. OFF by default (= M96: a list holding a BlurFilter goes to the M92
/// path, a lone BlurFilter to the fused blur): exact, but the PC benchmark of 1,934 SM63 menu lists showed no gain
/// (blur-only 1.001x, blur+glow 1.071x slower). Opt-in for a Wii A/B: sd:/wiiflash/m97-blur-on.txt, PC: WIIFLASH_M97_BLUR_ON.
pub static M97_TILED_BLUR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mission 93: the filter list applied to the tiled cache texture `buf` (see the section comment). Some((applied,
/// unsupported)) when done (the counts the M92 path reports), None with `buf` untouched when not applicable.
pub fn m93_filters_tiled(buf: &mut [u8], w: u32, h: u32, filt: &[Filter]) -> Option<(u32, u32)> {
    use std::sync::atomic::Ordering::Relaxed;
    #[cfg(not(target_os = "rvl-ios"))]
    m146_repeat_probe(buf, w, h, filt);
    if !M93_TILED.load(Relaxed) || !M61_FILTERS.load(Relaxed) || w == 0 || h == 0 || buf.len() < crate::texels::tiled_size(w, h) {
        return None;
    }
    let m97 = M97_TILED_BLUR.load(Relaxed);
    let decline = |why: usize| {
        m93_add(m93c::DECLINED, 1);
        m93_add(why, 1);
        None
    };
    let mut glows: Vec<(GlowFilter, i32, i32)> = Vec::new();
    // Mission 97: the list in order: Some(glow index) or None for a BlurFilter step (at most 64 steps of each kind
    // are taken; longer lists go to the M92 path)
    let mut steps: Vec<(Option<usize>, usize, usize, u8)> = Vec::new();
    let (mut unsupported, mut rx_max, mut ry_max, mut brx, mut bry) = (0u32, 0usize, 0usize, 0usize, 0usize);
    for f in filt {
        if let Some((g, dx, dy)) = m93_glow_of(f) {
            if !m61_blur_ok(g.blur_x.to_f32(), g.blur_y.to_f32()) {
                return decline(m93c::DECL_RADIUS);
            }
            if glows.try_reserve(1).is_err() || steps.try_reserve(1).is_err() || steps.len() >= 128 {
                return decline(m93c::DECL_MEM);
            }
            rx_max = rx_max.max(radius(g.blur_x.to_f32()));
            ry_max = ry_max.max(radius(g.blur_y.to_f32()));
            steps.push((Some(glows.len()), 0, 0, 0));
            glows.push((g, dx, dy));
        } else if let Filter::BlurFilter(b) = f {
            let (bx, by) = (b.blur_x.to_f32(), b.blur_y.to_f32());
            if !m97 || !m61_blur_ok(bx, by) {
                return decline(m93c::DECL_BLUR);
            }
            if steps.try_reserve(1).is_err() || steps.len() >= 128 {
                return decline(m93c::DECL_MEM);
            }
            let (rx, ry) = (radius(bx), radius(by));
            brx = brx.max(rx);
            bry = bry.max(ry);
            steps.push((None, rx, ry, b.num_passes()));
        } else if supported(f) {
            return decline(m93c::DECL_CMATRIX); // ColorMatrix: M92 path
        } else {
            unsupported += 1;
        }
    }
    let (wu, hu) = (w as usize, h as usize);
    let blurs = steps.iter().filter(|s| s.0.is_none()).count();
    // Mission 97: a list with BlurFilter steps: every step's memory is reserved before the first one runs (a refusal
    // leaves `buf` untouched), then the steps run in list order, each exactly as on its own (fused tiled blur =
    // untile + blur + re-tile; tile-order glow = the M92 glow on the untiled image). Without blur steps: M93 below.
    if blurs > 0 {
        let n = wu * hu;
        let g_tmp = wu + 2 * rx_max;
        let g_ring = (ry_max.min(hu) + M61_G) * wu;
        let b_tmp = (wu + 2 * brx) * 4;
        let b_ring = if bry < hu { (bry + M61_G) * wu * 4 } else { 0 };
        let tile_row = wu.div_ceil(4) * 64;
        let (mut a, mut tmp, mut sums, mut ring): (Vec<u8>, Vec<u8>, Vec<u16>, Vec<u8>) = Default::default();
        let (mut btmp, mut bsums, mut bring, mut band): (Vec<u8>, Vec<u16>, Vec<u8>, Vec<u8>) = Default::default();
        let has_glow = !glows.is_empty();
        if (has_glow
            && (a.try_reserve_exact(n).is_err() || tmp.try_reserve_exact(g_tmp).is_err() || sums.try_reserve_exact(wu).is_err()
                || ring.try_reserve_exact(g_ring).is_err()))
            || btmp.try_reserve_exact(b_tmp).is_err() || bsums.try_reserve_exact(wu * 4).is_err() || bring.try_reserve_exact(b_ring).is_err()
            || band.try_reserve_exact(tile_row).is_err()
        {
            return decline(m93c::DECL_MEM);
        }
        let bytes = if has_glow { n + g_tmp + wu * 2 + g_ring } else { 0 } + b_tmp + wu * 8 + b_ring + tile_row;
        m61_note_alloc(bytes);
        m61_note_peak(bytes);
        for &(gi, rx, ry, passes) in &steps {
            match gi {
                None => {
                    let us = m61_blur_tiled_core(buf, w, h, rx, ry, passes, &mut band, &mut btmp, &mut bsums, &mut bring);
                    m93_add(m93c::M97_BLURS, 1);
                    m93_add(m93c::M97_BLUR_US, us);
                    m61_add(m61c::BLUR_OPT, 1);
                }
                Some(i) => {
                    let (g, dx, dy) = &glows[i];
                    m93_glow_step(buf, wu, hu, g, *dx, *dy, &mut a, &mut tmp, &mut sums, &mut ring);
                }
            }
        }
        if has_glow {
            m93_add(m93c::GLOWS, glows.len() as u64);
        }
        m61_add(m61c::OTHER_FALLBACK, unsupported as u64);
        m93_zero_padding(buf, w, h);
        m93_add(m93c::LISTS, 1);
        m93_add(m93c::M97_LISTS, 1);
        return Some((glows.len() as u32 + blurs as u32, unsupported));
    }
    if !glows.is_empty() {
        let n = wu * hu;
        let tmp_need = wu + 2 * rx_max;
        // enough ring for every glow's radius (a glow with ry >= h uses none)
        let ring_full = (ry_max.min(hu) + M61_G) * wu;
        let (mut a, mut tmp, mut sums, mut ring): (Vec<u8>, Vec<u8>, Vec<u16>, Vec<u8>) = Default::default();
        if a.try_reserve_exact(n).is_err() || tmp.try_reserve_exact(tmp_need).is_err() || sums.try_reserve_exact(wu).is_err()
            || ring.try_reserve_exact(ring_full).is_err()
        {
            return decline(m93c::DECL_MEM);
        }
        m61_note_alloc(n + tmp_need + wu * 2 + ring_full);
        m61_note_peak(n + tmp_need + wu * 2 + ring_full);
        for (g, dx, dy) in &glows {
            m93_glow_step(buf, wu, hu, g, *dx, *dy, &mut a, &mut tmp, &mut sums, &mut ring);
        }
        m93_add(m93c::GLOWS, glows.len() as u64);
    } else {
        m93_add(m93c::NOOP_LISTS, 1);
    }
    m61_add(m61c::OTHER_FALLBACK, unsupported as u64);
    m93_zero_padding(buf, w, h);
    m93_add(m93c::LISTS, 1);
    Some((glows.len() as u32, unsupported))
}

pub fn apply_m61(buf: &mut [u8], w: u32, h: u32, f: &Filter) -> bool {
    let t = std::time::Instant::now();
    let on = M61_FILTERS.load(std::sync::atomic::Ordering::Relaxed);
    let r = match f {
        Filter::BlurFilter(b) => {
            if on && m61_blur::<4>(buf, w as usize * 4, w as usize, h as usize, b.blur_x.to_f32(), b.blur_y.to_f32(), b.num_passes()) {
                m61_add(m61c::BLUR_OPT, 1);
                true
            } else {
                m61_add(m61c::BLUR_FALLBACK, 1);
                apply(buf, w, h, f)
            }
        }
        Filter::GlowFilter(g) => {
            if on && m61_glow(buf, w, h, g, 0, 0) {
                m61_add(m61c::GLOW_OPT, 1);
                true
            } else if on && m92_refused(g) {
                false
            } else {
                m61_add(m61c::GLOW_FALLBACK, 1);
                apply(buf, w, h, f)
            }
        }
        Filter::DropShadowFilter(d) => {
            let ang = d.angle.to_f32();
            let dist = d.distance.to_f32();
            let (dx, dy) = ((ang.cos() * dist).round() as i32, (ang.sin() * dist).round() as i32);
            let ig = d.inner_glow_filter();
            if on && m61_glow(buf, w, h, &ig, dx, dy) {
                m61_add(m61c::GLOW_OPT, 1);
                true
            } else if on && m92_refused(&ig) {
                false
            } else {
                m61_add(m61c::GLOW_FALLBACK, 1);
                apply(buf, w, h, f)
            }
        }
        _ => {
            m61_add(m61c::OTHER_FALLBACK, 1);
            apply(buf, w, h, f)
        }
    };
    m61_add(m61c::FILTER_US, t.elapsed().as_micros() as u64);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_spreads_and_conserves() {
        let (w, h) = (21u32, 1u32);
        let mut b = vec![0u8; 21 * 4];
        b[10 * 4 + 3] = 210;
        blur(&mut b, w, h, 7.0, 0.0, 1, 3..4);
        // radius 3: 7 taps of 30
        assert_eq!((7..=13).map(|x| b[x * 4 + 3] as u32).collect::<Vec<_>>(), vec![30; 7]);
        assert_eq!(b[6 * 4 + 3], 0);
    }

    /// Mission 50: the fast passes give exactly the bytes of the M49 passes, for many sizes (including widths and
    /// heights of 1 and radii larger than the image), radii, pass counts and channel ranges, on pseudo-random data.
    #[test]
    fn m50_fast_blur_matches_m49_bytes() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let sizes = [(1, 1), (1, 9), (9, 1), (2, 3), (7, 5), (16, 16), (33, 17), (64, 3), (5, 70), (101, 47)];
        let mut cases = 0;
        for &(w, h) in &sizes {
            for r in [0usize, 1, 2, 3, 5, 8, 23, 60] {
                for chans in [0..4, 3..4, 1..3] {
                    let n = w * h * 4;
                    let src: Vec<u8> = (0..n).map(|i| if i % 7 == 0 { 255 } else { (rnd() >> 7) as u8 }).collect();
                    let (mut a, mut b) = (src.clone(), src.clone());
                    let mut t = Vec::new();
                    box_h(&mut a, &mut t, w, h, r, chans.clone());
                    box_h_fast(&mut b, &mut t, w, h, r, chans.clone());
                    assert_eq!(a, b, "box_h {w}x{h} r{r} {chans:?}");
                    let (mut s, mut ring) = (Vec::new(), Vec::new());
                    box_v(&mut a, &mut t, w, h, r, chans.clone());
                    assert!(box_v_fast(&mut b, &mut s, &mut ring, w, h, r, chans.clone()));
                    assert_eq!(a, b, "box_v {w}x{h} r{r} {chans:?}");
                    cases += 1;
                }
            }
        }
        // whole blur, several passes and fractional amounts, both switch settings
        for &(w, h) in &sizes {
            for (bx, by, q) in [(23.0f32, 23.0f32, 1u8), (2.23, 47.2, 2), (35.66, 5.7, 3), (1.4, 1.4, 1), (100.0, 3.0, 1)] {
                let src: Vec<u8> = (0..w * h * 4).map(|_| (rnd() >> 9) as u8).collect();
                let (mut a, mut b) = (src.clone(), src.clone());
                M50_FAST_BLUR.store(false, std::sync::atomic::Ordering::Relaxed);
                blur(&mut a, w as u32, h as u32, bx, by, q, 0..4);
                M50_FAST_BLUR.store(true, std::sync::atomic::Ordering::Relaxed);
                blur(&mut b, w as u32, h as u32, bx, by, q, 0..4);
                assert_eq!(a, b, "blur {w}x{h} {bx} {by} q{q}");
                cases += 1;
            }
        }
        assert_eq!(cases, 10 * 8 * 3 + 10 * 5);
    }

    /// Mission 50: the reciprocal division equals integer division for every possible box sum (0 ..= 255 * n + n / 2)
    /// of every window size n = 1 ..= 1023 (radius up to 511), and for the divide fallback sizes.
    #[test]
    fn m50_reciprocal_division_is_exact() {
        for n in (1u32..=1023).chain([4095, 4096, 4097, 9999]) {
            let d = Div::new(n);
            for x in 0..=255 * n + n / 2 {
                assert_eq!(d.div(x), x / n, "n {n} x {x}");
            }
        }
    }

    /// Mission 50 timing probe (PC; run with --ignored --nocapture): Stick Madness 2's 452x466 blur 23x23.
    #[test]
    #[ignore]
    fn m50_blur_timing_probe() {
        let (w, h) = (452usize, 466usize);
        let src: Vec<u8> = (0..w * h * 4).map(|i| (i * 31 % 251) as u8).collect();
        for (name, fast) in [("M49", false), ("M50", true), ("M49", false), ("M50", true)] {
            M50_FAST_BLUR.store(fast, std::sync::atomic::Ordering::Relaxed);
            let mut b = src.clone();
            let t = std::time::Instant::now();
            for _ in 0..10 {
                blur(&mut b, w as u32, h as u32, 23.0, 23.0, 1, 0..4);
            }
            let total = t.elapsed().as_micros() / 10;
            let mut t2 = Vec::new();
            let (mut s, mut ring) = (Vec::new(), Vec::new());
            let mut c = src.clone();
            let th = std::time::Instant::now();
            if fast { box_h_fast(&mut c, &mut t2, w, h, 11, 0..4) } else { box_h(&mut c, &mut t2, w, h, 11, 0..4) }
            let hu = th.elapsed().as_micros();
            let tv = std::time::Instant::now();
            if fast { assert!(box_v_fast(&mut c, &mut s, &mut ring, w, h, 11, 0..4)) } else { box_v(&mut c, &mut t2, w, h, 11, 0..4) }
            println!("{name}: blur {total} us per call | h pass {hu} us | v pass {} us", tv.elapsed().as_micros());
        }
        M50_FAST_BLUR.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Mission 61 test images: random, sparse (zero background with random blobs, the shape of a blurred cache),
    /// single pixels at corners/edges, all zero, all 255.
    fn m61_images(w: usize, h: usize, seed: u32) -> Vec<Vec<u8>> {
        let mut s = seed | 1;
        let mut rnd = move || { s ^= s << 13; s ^= s >> 17; s ^= s << 5; s };
        let n = w * h * 4;
        let mut v = vec![(0..n).map(|_| (rnd() >> 9) as u8).collect::<Vec<u8>>()];
        let mut sparse = vec![0u8; n];
        for _ in 0..3 {
            let (cx, cy) = (rnd() as usize % w, rnd() as usize % h);
            let (bw, bh) = (1 + rnd() as usize % w.div_ceil(3), 1 + rnd() as usize % h.div_ceil(3));
            for y in cy..(cy + bh).min(h) {
                for x in cx..(cx + bw).min(w) {
                    let a = (rnd() >> 24) as u8;
                    let i = (y * w + x) * 4;
                    sparse[i..i + 4].copy_from_slice(&[a / 2, a / 3, a, a]);
                }
            }
        }
        v.push(sparse);
        let mut dots = vec![0u8; n];
        for &(x, y) in &[(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (w / 2, h / 2)] {
            let i = (y * w + x) * 4;
            dots[i..i + 4].copy_from_slice(&[255, 7, 128, 255]);
        }
        v.push(dots);
        let mut one_chan = vec![0u8; n]; // non-zero only in one channel (the zero test must look at all four)
        one_chan[((h / 3) * w + w / 3) * 4 + 1] = 200;
        v.push(one_chan);
        v.push(vec![0u8; n]);
        v.push(vec![255u8; n]);
        v
    }

    /// Mission 61: the M61 blur gives exactly the bytes of the M50 blur (RGBA and one-byte plane), for many sizes
    /// (1 x 1 up to 101 x 47, radius larger than the image), blur amounts, pass counts and image kinds.
    #[test]
    fn m61_blur_matches_m50_bytes() {
        let sizes = [(1, 1), (1, 9), (9, 1), (2, 3), (7, 5), (16, 16), (33, 17), (64, 3), (5, 70), (101, 47)];
        let amounts = [(0.0f32, 0.0f32), (1.0, 1.0), (2.0, 2.0), (3.0, 5.0), (23.0, 23.0), (2.23, 47.2), (35.66, 5.7), (61.0, 61.0), (255.0, 4.0), (100.0, 255.0)];
        let mut cases = 0;
        for (si, &(w, h)) in sizes.iter().enumerate() {
            for (k, img) in m61_images(w, h, 77 + si as u32).into_iter().enumerate() {
                for &(bx, by) in &amounts {
                    for q in [1u8, 2, 3] {
                        let mut a = img.clone();
                        blur(&mut a, w as u32, h as u32, bx, by, q, 0..4);
                        let mut b = img.clone();
                        assert!(m61_blur::<4>(&mut b, w * 4, w, h, bx, by, q));
                        assert_eq!(a, b, "rgba {w}x{h} img{k} {bx} {by} q{q}");
                        // one-byte plane of channel 3 against the M50 3..4 pass
                        let mut c = img.clone();
                        blur(&mut c, w as u32, h as u32, bx, by, q, 3..4);
                        let mut p: Vec<u8> = img.chunks_exact(4).map(|x| x[3]).collect();
                        assert!(m61_blur::<1>(&mut p, w, w, h, bx, by, q));
                        assert_eq!(c.chunks_exact(4).map(|x| x[3]).collect::<Vec<u8>>(), p, "plane {w}x{h} img{k} {bx} {by} q{q}");
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 10 * 6 * 10 * 3);
        // capability: radius above 127 is refused and leaves the image untouched
        let mut big = vec![9u8; 4 * 4 * 4];
        assert!(!m61_blur_ok(300.0, 2.0));
        assert!(!m61_blur::<4>(&mut big, 16, 4, 4, 300.0, 2.0, 1));
        assert_eq!(big, vec![9u8; 64]);
    }

    /// Mission 61: the M61 glow / drop shadow gives exactly the bytes of the M50 glow for every mode (outer, inner,
    /// knockout, hide object), offsets, strengths (including > 1 and fractional), colours, alphas and passes.
    #[test]
    fn m61_glow_matches_m50_bytes() {
        use swf::{Color, Fixed16, Fixed8, GlowFilterFlags};
        let mut cases = 0;
        for &(w, h) in &[(1usize, 1usize), (6, 5), (31, 19), (40, 40)] {
            for (k, img) in m61_images(w, h, 5).into_iter().enumerate() {
                // premultiplied input: colour <= alpha
                let img: Vec<u8> = img.chunks_exact(4).flat_map(|p| [p[0].min(p[3]), p[1].min(p[3]), p[2].min(p[3]), p[3]]).collect();
                for flags in [0u8, 0x80, 0x40, 0x20, 0x80 | 0x40, 0x80 | 0x20, 0x40 | 0x20, 0xE0] {
                    for &(bx, by, strength, q) in &[(4.0f32, 4.0f32, 1.0f32, 1u8), (23.0, 9.0, 2.5, 1), (2.0, 2.0, 0.37, 2), (10.0, 10.0, 255.0, 3)] {
                        let f = GlowFilter {
                            color: Color { r: 200, g: 30, b: 255, a: 180 },
                            blur_x: Fixed16::from_f32(bx),
                            blur_y: Fixed16::from_f32(by),
                            strength: Fixed8::from_f32(strength),
                            flags: GlowFilterFlags::from_bits_retain(flags | q),
                        };
                        for &(dx, dy) in &[(0, 0), (3, -2), (-7, 5), (100, 0)] {
                            let mut a = img.clone();
                            glow(&mut a, w as u32, h as u32, &f, dx, dy);
                            let mut b = img.clone();
                            assert!(m61_glow(&mut b, w as u32, h as u32, &f, dx, dy));
                            assert_eq!(a, b, "glow {w}x{h} img{k} flags {flags:#x} {bx} {by} s{strength} q{q} d{dx},{dy}");
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 4 * 6 * 8 * 4 * 4);
    }

    /// Mission 61: the fused tiled blur gives exactly the bytes of the M60 steps (untile in place, M50 blur, tile in
    /// place) over the whole buffer, padding texels and bytes after the texture included, for widths and heights not
    /// multiple of 4, radii larger than the image, 1-3 passes, and dense / sparse / dot / zero / full images.
    #[test]
    fn m61_fused_tiled_blur_matches_m60_bytes() {
        use crate::texels;
        use swf::{BlurFilter, BlurFilterFlags, Fixed16};
        let mut seed = 0x51ED_2701u32;
        let mut band = Vec::new();
        let sizes = [(1usize, 1usize), (3, 7), (4, 4), (5, 9), (17, 13), (33, 30), (64, 5), (6, 66), (101, 47), (452, 41)];
        let amounts = [(0.0f32, 0.0f32), (2.0, 2.0), (3.0, 9.0), (23.0, 23.0), (2.23, 47.2), (61.0, 7.0), (255.0, 255.0)];
        let mut cases = 0;
        for (si, &(w, h)) in sizes.iter().enumerate() {
            for (k, img) in m61_images(w, h, 900 + si as u32).into_iter().enumerate() {
                let n = texels::tiled_size(w as u32, h as u32) + 32;
                let mut tiled: Vec<u8> = (0..n).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed >> 7) as u8 }).collect();
                texels::tile_rgba8(&img, w as u32, h as u32, w * 4, &mut tiled);
                // random bytes in the padding texels, as a GX copy may leave
                for &(bx, by) in &amounts {
                    for q in [1u8, 2, 3] {
                        let f = BlurFilter { blur_x: Fixed16::from_f32(bx), blur_y: Fixed16::from_f32(by), flags: BlurFilterFlags::from_passes(q) };
                        let mut a = tiled.clone();
                        texels::untile_rgba8_in_place(&mut a, w as u32, h as u32, &mut band);
                        // (Mission 93: `apply` never reads M61_FILTERS; the switch is no longer toggled here, so tests running
                        // in parallel always see it on)
                        assert!(apply(&mut a[..w * h * 4], w as u32, h as u32, &Filter::BlurFilter(f.clone())));
                        texels::tile_rgba8_in_place(&mut a, w as u32, h as u32, &mut band);
                        let mut b = tiled.clone();
                        let done = m61_blur_tiled(&mut b, w as u32, h as u32, &f, &mut band);
                        if m61_blur_ok(bx, by) {
                            assert!(done.is_some());
                            assert_eq!(a, b, "fused {w}x{h} img{k} {bx} {by} q{q}");
                        } else {
                            assert!(done.is_none());
                            assert_eq!(b, tiled, "declined fused call changed the buffer");
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 10 * 6 * 7 * 3);
    }

    /// Mission 61 probe (PC; --ignored --nocapture): vertical pass top-down vs bottom-up on the same image, same bytes.
    #[test]
    #[ignore]
    fn m61_v_direction_probe() {
        for &(w, h, r) in &[(452usize, 466usize, 11usize), (452, 466, 1), (640, 343, 30)] {
            let img = &m61_images(w, h, 3)[0];
            let nz = Rect { x0: 0, x1: w, y0: 0, y1: h };
            let (mut sums, mut ring) = (Vec::with_capacity(w * 4), Vec::with_capacity((r + M61_G) * w * 4));
            let mut best = [u128::MAX; 2];
            let mut outs = [Vec::new(), Vec::new()];
            for _ in 0..7 {
                for dir in 0..2 {
                    let mut b = img.clone();
                    let t = std::time::Instant::now();
                    if dir == 0 { m61_v::<4, true>(&mut b, w * 4, h, nz, r, &mut sums, &mut ring, &mut |_, _| {}); } else { m61_v::<4, false>(&mut b, w * 4, h, nz, r, &mut sums, &mut ring, &mut |_, _| {}); }
                    best[dir] = best[dir].min(t.elapsed().as_nanos());
                    outs[dir] = b;
                }
            }
            assert_eq!(outs[0], outs[1]);
            println!("{w}x{h} r{r}: down {:.2} ms, up {:.2} ms", best[0] as f64 / 1e6, best[1] as f64 / 1e6);
        }
    }

    /// Mission 61 benchmark on dumped real inputs (PC; run with --ignored --nocapture and M61_BENCH_DIR=<dump dir>,
    /// optional M61_BENCH_REPS). For each dump: untile, filters, tile with the M60 code and with the M61 code; checks that
    /// the final texture bytes are identical; prints per-phase totals and per-size-class totals.
    #[test]
    #[ignore]
    fn m61_bench_dumps() {
        use crate::texels;
        use swf::{BlurFilter, BlurFilterFlags, Color, Fixed16, Fixed8, GlowFilterFlags};
        let Some(dir) = std::env::var_os("M61_BENCH_DIR") else { println!("M61_BENCH_DIR not set"); return };
        let dir = std::path::PathBuf::from(dir);
        let reps: usize = std::env::var("M61_BENCH_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        let fused = std::env::var_os("M61_BENCH_NOFUSE").is_none();
        M61_FUSED.store(fused, std::sync::atomic::Ordering::Relaxed);
        println!("M61 bench mode: {}", if fused { "fused tiled blur" } else { "unfused (three whole-image steps)" });
        let index = std::fs::read_to_string(dir.join("index.txt")).expect("index.txt");
        // phase totals in ns: [untile, filter, tile] for M60 and M61
        let (mut t60, mut t61) = ([0u128; 3], [0u128; 3]);
        let mut classes: std::collections::BTreeMap<String, (usize, u128, u128, u64)> = Default::default();
        let (mut n, mut px_total) = (0usize, 0u64);
        let mut band = Vec::new();
        for line in index.lines() {
            let mut it = line.split(' ');
            let (k, _frame, w, h) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap().parse::<u32>().unwrap(), it.next().unwrap().parse::<u32>().unwrap());
            let rest: Vec<&str> = it.collect();
            let rest = rest.join(" ");
            let mut filts = Vec::new();
            let mut label = String::new();
            for f in rest.split(';') {
                let v: Vec<&str> = f.split(' ').collect();
                match v[0] {
                    "blur" => {
                        let b = BlurFilter { blur_x: Fixed16::from_bits(v[1].parse().unwrap()), blur_y: Fixed16::from_bits(v[2].parse().unwrap()), flags: BlurFilterFlags::from_bits_retain(v[3].parse().unwrap()) };
                        label = format!("blur r{} q{}", radius(b.blur_x.to_f32()).max(radius(b.blur_y.to_f32())), b.num_passes());
                        filts.push(Filter::BlurFilter(b));
                    }
                    "glow" => {
                        let p: Vec<i64> = v[1..].iter().map(|x| x.parse().unwrap()).collect();
                        let g = GlowFilter { color: Color { r: p[0] as u8, g: p[1] as u8, b: p[2] as u8, a: p[3] as u8 }, blur_x: Fixed16::from_bits(p[4] as i32), blur_y: Fixed16::from_bits(p[5] as i32), strength: Fixed8::from_bits(p[6] as i16), flags: GlowFilterFlags::from_bits_retain(p[7] as u8) };
                        label = format!("glow r{}", radius(g.blur_x.to_f32()).max(radius(g.blur_y.to_f32())));
                        filts.push(Filter::GlowFilter(g));
                    }
                    _ => {}
                }
            }
            if filts.is_empty() {
                continue;
            }
            let tiled = std::fs::read(dir.join(format!("{k}.bin"))).unwrap();
            let px = w as u64 * h as u64;
            let size = if px > 200_000 { "big" } else if px > 40_000 { "mid" } else { "small" };
            let class = format!("{label} {size}");
            let n4 = px as usize * 4;
            let mut best = [[u128::MAX; 3]; 2];
            let mut outs: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
            for _ in 0..reps {
                for m61 in [false, true] {
                    let mut b = tiled.clone();
                    M61_FILTERS.store(m61, std::sync::atomic::Ordering::Relaxed);
                    if m61 && M61_FUSED.load(std::sync::atomic::Ordering::Relaxed) {
                        if let [Filter::BlurFilter(bf)] = filts.as_slice() {
                            // the renderer's path for a lone blur: fused untile + blur + tile
                            let t = std::time::Instant::now();
                            m61_blur_tiled(&mut b, w, h, bf, &mut band).expect("fused");
                            let all = t.elapsed().as_nanos();
                            // fused: the conversions are inside the filter phase (not separable without per-band timers)
                            best[1] = [0, best[1][1].min(all), 0];
                            outs[1] = b;
                            continue;
                        }
                    }
                    let t = std::time::Instant::now();
                    if m61 { texels::m61_untile_rgba8_in_place(&mut b, w, h, &mut band) } else { texels::untile_rgba8_in_place(&mut b, w, h, &mut band) }
                    let tu = t.elapsed().as_nanos();
                    let t = std::time::Instant::now();
                    for f in &filts {
                        M61_FILTERS.store(m61, std::sync::atomic::Ordering::Relaxed);
                        assert!(apply_m61(&mut b[..n4], w, h, f));
                    }
                    let tf = t.elapsed().as_nanos();
                    let t = std::time::Instant::now();
                    if m61 { texels::m61_tile_rgba8_in_place(&mut b, w, h, &mut band) } else { texels::tile_rgba8_in_place(&mut b, w, h, &mut band) }
                    let tt = t.elapsed().as_nanos();
                    let i = m61 as usize;
                    best[i] = [best[i][0].min(tu), best[i][1].min(tf), best[i][2].min(tt)];
                    outs[i] = b;
                }
            }
            M61_FILTERS.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(outs[0], outs[1], "dump {k} {w}x{h} {rest}: M61 bytes differ from M60");
            for j in 0..3 {
                t60[j] += best[0][j];
                t61[j] += best[1][j];
            }
            let e = classes.entry(class).or_default();
            e.0 += 1;
            e.1 += best[0].iter().sum::<u128>();
            e.2 += best[1].iter().sum::<u128>();
            e.3 += px;
            n += 1;
            px_total += px;
        }
        let ms = |v: u128| v as f64 / 1e6;
        println!("M61 counters (all reps): H {} ms, V {} ms, glow {} ms, pixels done {} k of {} k ({:.1}%), scratch peak {} KiB",
            m61_get(m61c::H_US) / 1000, m61_get(m61c::V_US) / 1000, m61_get(m61c::GLOW_US) / 1000, m61_get(m61c::PX_DONE) / 1000,
            m61_get(m61c::PX_IN) / 1000, 100.0 * m61_get(m61c::PX_DONE) as f64 / m61_get(m61c::PX_IN).max(1) as f64, m61_get(m61c::SCRATCH_PEAK) / 1024);
        println!("M61 bench: {n} dumps, {:.1} Mpx, byte-identical: all", px_total as f64 / 1e6);
        println!("phase      M60 ms   M61 ms   ratio");
        for (j, name) in ["untile", "filters", "tile"].iter().enumerate() {
            println!("{name:8} {:8.2} {:8.2}   {:.3}", ms(t60[j]), ms(t61[j]), t61[j] as f64 / t60[j].max(1) as f64);
        }
        let (a, b): (u128, u128) = (t60.iter().sum(), t61.iter().sum());
        println!("total    {:8.2} {:8.2}   {:.3}", ms(a), ms(b), b as f64 / a.max(1) as f64);
        println!("class                  count   Mpx   M60 ms   M61 ms  ratio  M60 ns/px  M61 ns/px");
        for (c, (cn, a, b, p)) in classes {
            println!("{c:22} {cn:5} {:5.2} {:8.2} {:8.2}  {:.3}  {:8.2}  {:8.2}", p as f64 / 1e6, ms(a), ms(b), b as f64 / a.max(1) as f64, a as f64 / p as f64, b as f64 / p as f64);
        }
    }

    #[test]
    fn m104_round_u8_equals_round_for_every_f32_in_range() {
        // every f32 bit pattern from +0 to 256.0 (and beyond to 512 for margin), plus -0.0 and NaN
        let mut bits = 0u32;
        let mut bad: Vec<(u32, u8, u8)> = Vec::new();
        let end = 512.0f32.to_bits();
        while bits <= end {
            let x = f32::from_bits(bits);
            if m104_round_u8(x) != x.round() as u8 {
                bad.push((bits, m104_round_u8(x), x.round() as u8));
            }
            bits += 1;
        }
        println!("m104 round mismatches against this platform's roundf: {} {:x?}", bad.len(), &bad[..bad.len().min(20)]);
        assert!(bad.is_empty());
        for x in [-0.0f32, f32::NAN] {
            assert_eq!(m104_round_u8(x), x.round() as u8);
        }
    }

    /// newlib's roundf (libm/common/sf_round.c; the same instructions as devkitPPC's libm.a roundf disassembly).
    fn newlib_roundf(x: f32) -> f32 {
        let mut w = x.to_bits() as i32;
        let e = ((w & 0x7f80_0000) >> 23) - 127;
        if e < 23 {
            if e < 0 {
                w &= 0x8000_0000u32 as i32;
                if e == -1 {
                    w |= 127 << 23;
                }
            } else {
                let mask = 0x007f_ffff >> e;
                if w & mask == 0 {
                    return x;
                }
                w += 0x0040_0000 >> e;
                w &= !mask;
            }
        } else {
            return if e == 128 { x + x } else { x };
        }
        f32::from_bits(w as u32)
    }

    #[test]
    fn m104_round_u8_equals_newlib_roundf_for_every_f32_in_range() {
        let end = 512.0f32.to_bits();
        let mut bad = 0u64;
        for bits in 0..=end {
            let x = f32::from_bits(bits);
            if m104_round_u8_exact(x) != newlib_roundf(x) as u8 {
                bad += 1;
            }
        }
        for x in [-0.0f32, f32::NAN] {
            assert_eq!(m104_round_u8_exact(x), newlib_roundf(x) as u8);
        }
        assert_eq!(bad, 0);
        assert_eq!(newlib_roundf(0.49999997), 0.0);
        assert_eq!(newlib_roundf(2.5), 3.0);
    }

    #[test]
    fn m104_color_matrix_fast_equals_m103() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..200 {
            let mut m = [0f32; 20];
            for (i, v) in m.iter_mut().enumerate() {
                let r = (rnd() % 20001) as f32 / 10000.0 - 1.0;
                *v = if i % 5 == 4 { r * 255.0 } else { r * 2.0 };
            }
            if case == 0 {
                m = [0.3086, 0.6094, 0.082, 0., 0., 0.3086, 0.6094, 0.082, 0., 0., 0.3086, 0.6094, 0.082, 0., 0., 0., 0., 0., 1., 0.];
            }
            // premultiplied pixels with runs, zeros and random values
            let mut px = Vec::new();
            for k in 0..4096 {
                let a = if k % 7 == 0 { 0 } else { (rnd() % 256) as u8 };
                let c = |r: u32| ((r % 256) * a as u32 / 255) as u8;
                let p = if k % 5 < 2 && !px.is_empty() { px[px.len() - 4..].to_vec() } else { vec![c(rnd()), c(rnd()), c(rnd()), a] };
                px.extend_from_slice(&p);
            }
            let mut a = px.clone();
            let mut b = px.clone();
            M104_CMATRIX_FAST.store(false, std::sync::atomic::Ordering::Relaxed);
            color_matrix(&mut a, &m);
            M104_CMATRIX_FAST.store(true, std::sync::atomic::Ordering::Relaxed);
            color_matrix(&mut b, &m);
            assert_eq!(a, b, "case {case}");
        }
    }

    #[test]
    fn color_matrix_grayscale_and_identity() {
        let mut px = vec![200, 100, 0, 255];
        let id = [1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0.];
        color_matrix(&mut px, &id);
        assert_eq!(px, vec![200, 100, 0, 255]);
        let swap = [0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 1., 0.];
        color_matrix(&mut px, &swap);
        assert_eq!(px, vec![0, 100, 200, 255]);
    }
}

/// Mission 93: tile-order glow lists against the M92 path (untile, apply_m61 per filter, tile).
#[cfg(test)]
mod m93_tests {
    use super::*;
    use crate::texels;
    use swf::{BevelFilter, BevelFilterFlags, Color, DropShadowFilter, DropShadowFilterFlags, Fixed16, Fixed8, GlowFilterFlags};

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn below(&mut self, n: u32) -> u32 {
            self.next() % n.max(1)
        }
    }

    /// The renderer's M92 path for a filtered cache texture held in tile order.
    pub(super) fn m92_path(tiled: &mut [u8], w: u32, h: u32, filts: &[Filter]) {
        let mut band = Vec::new();
        if let [Filter::BlurFilter(b)] = filts {
            if m61_blur_tiled(tiled, w, h, b, &mut band).is_some() {
                return;
            }
        }
        texels::m61_untile_rgba8_in_place(tiled, w, h, &mut band);
        let n4 = (w * h * 4) as usize;
        for f in filts {
            apply_m61(&mut tiled[..n4], w, h, f);
        }
        texels::m61_tile_rgba8_in_place(tiled, w, h, &mut band);
    }

    pub(super) fn bevel() -> Filter {
        Filter::BevelFilter(BevelFilter {
            shadow_color: Color { r: 0, g: 0, b: 0, a: 255 },
            highlight_color: Color { r: 255, g: 255, b: 255, a: 255 },
            blur_x: Fixed16::from_f32(4.0),
            blur_y: Fixed16::from_f32(4.0),
            angle: Fixed16::from_f32(0.78),
            distance: Fixed16::from_f32(4.0),
            strength: Fixed8::from_f32(1.0),
            flags: BevelFilterFlags::from_bits_retain(0x80 | 0x20 | 1),
        })
    }

    /// A random premultiplied picture in tile order: transparent border, opaque and soft areas, random padding texels
    /// (GX copies leave whatever the EFB had there).
    fn picture(r: &mut Rng, w: u32, h: u32) -> Vec<u8> {
        let mut rows = vec![0u8; (w * h * 4) as usize];
        let (cx, cy, rad) = (r.below(w) as i32, r.below(h) as i32, 1 + r.below(w.max(h)) as i32);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let d2 = (x - cx) * (x - cx) + (y - cy) * (y - cy);
                let a: u32 = match r.below(10) {
                    0 => r.below(256),
                    _ if d2 <= rad * rad => 255,
                    _ if d2 <= (rad + 2) * (rad + 2) => r.below(256),
                    _ => 0,
                };
                let o = ((y as u32 * w + x as u32) * 4) as usize;
                for c in 0..3 {
                    rows[o + c] = (r.below(256) * a / 255) as u8;
                }
                rows[o + 3] = a as u8;
            }
        }
        let mut t = vec![0u8; texels::tiled_size(w, h)];
        texels::tile_rgba8(&rows, w, h, w as usize * 4, &mut t);
        // random bytes in the padding texels
        let bw = w.div_ceil(4) as usize;
        for by in 0..h.div_ceil(4) as usize {
            for bx in 0..bw {
                for py in 0..4 {
                    for px in 0..4 {
                        if bx * 4 + px >= w as usize || by * 4 + py >= h as usize {
                            let blk = (by * bw + bx) * 64;
                            let i = (py * 4 + px) * 2;
                            for o in [blk + i, blk + i + 1, blk + 32 + i, blk + 33 + i] {
                                t[o] = r.below(256) as u8;
                            }
                        }
                    }
                }
            }
        }
        t
    }

    fn random_glow(r: &mut Rng) -> Filter {
        let color = Color { r: r.below(256) as u8, g: r.below(256) as u8, b: r.below(256) as u8, a: r.below(256) as u8 };
        let blur = [0.0f32, 1.0, 2.0, 2.4, 5.3, 8.1, 13.0, 31.0, 60.0][r.below(9) as usize];
        let blur_y = if r.below(3) == 0 { [0.0f32, 3.0, 9.5][r.below(3) as usize] } else { blur };
        let flags = (r.below(8) as u8) << 5 | (1 + r.below(3) as u8);
        let strength = [0.0f32, 0.5, 1.0, 2.0, 10.0, 255.0][r.below(6) as usize];
        if r.below(3) == 0 {
            Filter::DropShadowFilter(DropShadowFilter {
                color,
                blur_x: Fixed16::from_f32(blur),
                blur_y: Fixed16::from_f32(blur_y),
                angle: Fixed16::from_f32(r.below(628) as f32 / 100.0),
                distance: Fixed16::from_f32([0.0f32, 1.0, 3.0, 7.5, 40.0][r.below(5) as usize]),
                strength: Fixed8::from_f32(strength),
                flags: DropShadowFilterFlags::from_bits_retain(flags),
            })
        } else {
            Filter::GlowFilter(GlowFilter {
                color,
                blur_x: Fixed16::from_f32(blur),
                blur_y: Fixed16::from_f32(blur_y),
                strength: Fixed8::from_f32(strength),
                flags: GlowFilterFlags::from_bits_retain(flags),
            })
        }
    }

    #[test]
    fn m93_tiled_glow_lists_equal_m92_path() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        let mut done = 0;
        for case in 0..600 {
            let (w, h) = (1 + r.below(45), 1 + r.below(45));
            let n = 1 + r.below(4) as usize;
            let filts: Vec<Filter> = (0..n).map(|_| if r.below(4) == 0 { bevel() } else { random_glow(&mut r) }).collect();
            let src = picture(&mut r, w, h);
            let mut a = src.clone();
            m92_path(&mut a, w, h, &filts);
            let mut b = src.clone();
            let got = m93_filters_tiled(&mut b, w, h, &filts);
            assert!(got.is_some(), "case {case}: declined");
            assert_eq!(a, b, "case {case}: {w}x{h} {filts:?}");
            done += 1;
        }
        assert_eq!(done, 600);
    }

    #[test]
    fn m93_unsupported_only_list_zeroes_padding_only() {
        let mut r = Rng(77);
        for (w, h) in [(1, 1), (3, 5), (4, 4), (7, 9), (16, 3), (33, 34)] {
            let src = picture(&mut r, w, h);
            let mut a = src.clone();
            m92_path(&mut a, w, h, &[bevel(), bevel()]);
            let mut b = src.clone();
            assert_eq!(m93_filters_tiled(&mut b, w, h, &[bevel(), bevel()]), Some((0, 2)));
            assert_eq!(a, b, "{w}x{h}");
        }
    }

    #[test]
    fn m93_declines_blur_colour_matrix_and_large_radius() {
        let mut r = Rng(5);
        let src = picture(&mut r, 20, 20);
        let blur = Filter::BlurFilter(swf::BlurFilter { blur_x: Fixed16::from_f32(4.0), blur_y: Fixed16::from_f32(4.0), flags: swf::BlurFilterFlags::from_bits_retain(1 << 3) });
        let cm = Filter::ColorMatrixFilter(swf::ColorMatrixFilter { matrix: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0] });
        let big = Filter::GlowFilter(GlowFilter { color: Color { r: 1, g: 2, b: 3, a: 255 }, blur_x: Fixed16::from_f32(400.0), blur_y: Fixed16::from_f32(4.0), strength: Fixed8::from_f32(1.0), flags: GlowFilterFlags::from_bits_retain(0x21) });
        let _l = M97_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Mission 97 off = M96: any BlurFilter declines the list
        M97_TILED_BLUR.store(false, std::sync::atomic::Ordering::Relaxed);
        let mut b = src.clone();
        let off = m93_filters_tiled(&mut b, 20, 20, &[blur.clone()]);
        M97_TILED_BLUR.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(off, None);
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                M97_TILED_BLUR.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let _restore = Restore;
        assert_eq!(b, src, "buffer touched although declined");
        let huge_blur = Filter::BlurFilter(swf::BlurFilter { blur_x: Fixed16::from_f32(300.0), blur_y: Fixed16::from_f32(4.0), flags: swf::BlurFilterFlags::from_bits_retain(1 << 3) });
        for list in [vec![random_glow(&mut r), cm], vec![big], vec![random_glow(&mut r), huge_blur]] {
            let mut b = src.clone();
            assert_eq!(m93_filters_tiled(&mut b, 20, 20, &list), None);
            assert_eq!(b, src, "buffer touched although declined");
        }
    }

    /// Mission 97 tests that switch M97_TILED_BLUR hold this lock.
    static M97_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn random_blur(r: &mut Rng) -> Filter {
        let bx = [0.0f32, 1.0, 2.0, 2.42, 4.0, 7.3, 13.8, 25.0, 60.0][r.below(9) as usize];
        let by = if r.below(3) == 0 { [0.0f32, 3.0, 9.5, 100.0][r.below(4) as usize] } else { bx };
        Filter::BlurFilter(swf::BlurFilter { blur_x: Fixed16::from_f32(bx), blur_y: Fixed16::from_f32(by), flags: swf::BlurFilterFlags::from_bits_retain(((1 + r.below(3)) as u8) << 3) })
    }

    /// Mission 97: lists holding BlurFilter steps (with glows, drop shadows and unsupported filters, in any order) give
    /// exactly the bytes of the M92 path (untile, every filter in order, re-tile; a lone blur: the fused blur).
    #[test]
    fn m97_blur_lists_equal_m92_path() {
        let _l = M97_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                M97_TILED_BLUR.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }
        M97_TILED_BLUR.store(true, std::sync::atomic::Ordering::Relaxed);
        let _restore = Restore;
        let mut r = Rng(0x9700_f117_e255_0001);
        let mut done = 0;
        for case in 0..700 {
            let (w, h) = (1 + r.below(50), 1 + r.below(50));
            let n = 1 + r.below(4) as usize;
            let mut filts: Vec<Filter> = (0..n).map(|_| match r.below(5) { 0 => bevel(), 1 | 2 => random_blur(&mut r), _ => random_glow(&mut r) }).collect();
            if !filts.iter().any(|f| matches!(f, Filter::BlurFilter(_))) {
                filts.insert(r.below(n as u32 + 1) as usize, random_blur(&mut r));
            }
            let src = picture(&mut r, w, h);
            let mut a = src.clone();
            m92_path(&mut a, w, h, &filts);
            let mut b = src.clone();
            let got = m93_filters_tiled(&mut b, w, h, &filts);
            assert!(got.is_some(), "case {case}: declined {filts:?}");
            assert_eq!(a, b, "case {case}: {w}x{h} {filts:?}");
            done += 1;
        }
        // the SM63 menu sizes and lists (566x324: blur then glow; a lone blur; two glows around bevels)
        let menu: [Vec<Filter>; 3] = [
            vec![Filter::BlurFilter(swf::BlurFilter { blur_x: Fixed16::from_bits(904390), blur_y: Fixed16::from_bits(904390), flags: swf::BlurFilterFlags::from_bits_retain(8) }),
                 Filter::GlowFilter(GlowFilter { color: Color { r: 0, g: 0, b: 51, a: 255 }, blur_x: Fixed16::from_bits(-27670), blur_y: Fixed16::from_bits(-27670), strength: Fixed8::from_bits(0), flags: GlowFilterFlags::from_bits_retain(33) })],
            vec![Filter::BlurFilter(swf::BlurFilter { blur_x: Fixed16::from_bits(158742), blur_y: Fixed16::from_bits(158742), flags: swf::BlurFilterFlags::from_bits_retain(24) })],
            vec![random_glow(&mut r), bevel(), random_blur(&mut r), random_glow(&mut r), bevel()],
        ];
        for list in &menu {
            let src = picture(&mut r, 566, 324);
            let mut a = src.clone();
            m92_path(&mut a, 566, 324, list);
            let mut b = src.clone();
            assert!(m93_filters_tiled(&mut b, 566, 324, list).is_some());
            assert!(a == b, "menu list {list:?}");
            done += 1;
        }
        assert_eq!(done, 703);
    }

    /// Ignored benchmark: M61_BENCH_DIR (a WIIFLASH_M61_DUMP folder) through the M92 path and the M93 path; asserts
    /// identical bytes for every dump and prints the times (PC).
    #[test]
    #[ignore]
    fn m93_bench_dumps() {
        use swf::{BlurFilter, BlurFilterFlags};
        let Some(dir) = std::env::var_os("M61_BENCH_DIR") else { println!("M61_BENCH_DIR not set"); return };
        let dir = std::path::PathBuf::from(dir);
        let reps: usize = std::env::var("M61_BENCH_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        let index = std::fs::read_to_string(dir.join("index.txt")).expect("index.txt");
        let mut classes: std::collections::BTreeMap<String, (usize, u128, u128, u64)> = Default::default();
        let (mut t92, mut t93, mut n, mut px_total, mut declined) = (0u128, 0u128, 0usize, 0u64, 0usize);
        for line in index.lines() {
            let mut it = line.split(' ');
            let (k, _frame, w, h) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap().parse::<u32>().unwrap(), it.next().unwrap().parse::<u32>().unwrap());
            let rest = it.collect::<Vec<_>>().join(" ");
            let mut filts = Vec::new();
            let mut label = Vec::new();
            for f in rest.split(';') {
                let v: Vec<&str> = f.split(' ').collect();
                match v[0] {
                    "blur" => {
                        filts.push(Filter::BlurFilter(BlurFilter { blur_x: Fixed16::from_bits(v[1].parse().unwrap()), blur_y: Fixed16::from_bits(v[2].parse().unwrap()), flags: BlurFilterFlags::from_bits_retain(v[3].parse().unwrap()) }));
                        label.push("blur");
                    }
                    "glow" => {
                        let p: Vec<i64> = v[1..].iter().map(|x| x.parse().unwrap()).collect();
                        let g = GlowFilter { color: Color { r: p[0] as u8, g: p[1] as u8, b: p[2] as u8, a: p[3] as u8 }, blur_x: Fixed16::from_bits(p[4] as i32), blur_y: Fixed16::from_bits(p[5] as i32), strength: Fixed8::from_bits(p[6] as i16), flags: GlowFilterFlags::from_bits_retain(p[7] as u8) };
                        label.push(if g.is_inner() { "iglow" } else { "glow" });
                        filts.push(Filter::GlowFilter(g));
                    }
                    "other" => {
                        filts.push(bevel());
                        label.push("other");
                    }
                    _ => {}
                }
            }
            if filts.is_empty() {
                continue;
            }
            let tiled = std::fs::read(dir.join(format!("{k}.bin"))).unwrap();
            let px = w as u64 * h as u64;
            let mut best = [u128::MAX; 2];
            let mut outs: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
            for _ in 0..reps {
                let mut a = tiled.clone();
                let t = std::time::Instant::now();
                m92_path(&mut a, w, h, &filts);
                best[0] = best[0].min(t.elapsed().as_nanos());
                outs[0] = a;
                let mut b = tiled.clone();
                let t = std::time::Instant::now();
                if m93_filters_tiled(&mut b, w, h, &filts).is_none() {
                    m92_path(&mut b, w, h, &filts);
                }
                best[1] = best[1].min(t.elapsed().as_nanos());
                outs[1] = b;
            }
            if m93_filters_tiled(&mut tiled.clone(), w, h, &filts).is_none() {
                declined += 1;
            }
            assert_eq!(outs[0], outs[1], "dump {k} {w}x{h} {rest}: M93 bytes differ from M92");
            t92 += best[0];
            t93 += best[1];
            let e = classes.entry(label.join(";")).or_default();
            e.0 += 1;
            e.1 += best[0];
            e.2 += best[1];
            e.3 += px;
            n += 1;
            px_total += px;
        }
        let ms = |v: u128| v as f64 / 1e6;
        println!("M93 bench: {n} dumps, {:.1} Mpx, byte-identical: all, declined (M92 path) {declined}", px_total as f64 / 1e6);
        println!("total  M92 {:.2} ms  M93 {:.2} ms  ratio {:.3}", ms(t92), ms(t93), t93 as f64 / t92.max(1) as f64);
        println!("M93 counters (all reps): fill {} ms, blur {} ms, composite {} ms",
            m93_get(m93c::FILL_US) / 1000, m93_get(m93c::BLUR_US) / 1000, m93_get(m93c::COMP_US) / 1000);
        println!("class                              count   Mpx   M92 ms   M93 ms  ratio");
        for (c, (cn, a, b, p)) in classes {
            println!("{c:34} {cn:5} {:5.2} {:8.2} {:8.2}  {:.3}", p as f64 / 1e6, ms(a), ms(b), b as f64 / a.max(1) as f64);
        }
    }
}

#[cfg(test)]
mod m106_fill_tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Mission 106: the clipped-span offset fill equals the M93 per-pixel loop for every offset sign/size (inside, partly
    /// outside, wholly outside), inner and outer glows, and odd sizes (partial 4x4 blocks).
    #[test]
    fn m106_offset_fill_equals_m93_loop() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let mut cases = 0;
        for &(w, h) in &[(1usize, 1usize), (3, 5), (4, 4), (141, 47), (17, 9), (64, 3)] {
            let bw = w.div_ceil(4);
            let buf: Vec<u8> = (0..h.div_ceil(4) * bw * 64).map(|_| rnd() as u8).collect();
            for inner in [false, true] {
                for &(dx, dy) in &[(1i32, 0i32), (0, 1), (-1, 0), (0, -1), (4, 4), (-3, 7), (5, -2), (200, 0), (0, -200), (-141, -47), (140, 46), (i32::MAX / 2, 1), (-(i32::MAX / 2), -1)] {
                    M106_FILL.store(false, Relaxed);
                    m93_fill_plane(&buf, w, h, inner, dx, dy, &mut a);
                    M106_FILL.store(true, Relaxed);
                    m93_fill_plane(&buf, w, h, inner, dx, dy, &mut b);
                    assert_eq!(a, b, "{w}x{h} inner {inner} offset ({dx}, {dy})");
                    cases += 1;
                }
            }
        }
        assert_eq!(cases, 6 * 2 * 13);
    }
}

#[cfg(test)]
mod m107_glow_tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    fn rnd(seed: &mut u32) -> u32 { *seed ^= *seed << 13; *seed ^= *seed >> 17; *seed ^= *seed << 5; *seed }

    /// Mission 107: every glow step (offset plane written once, radius-0 blur skipped, composite group/opaque skips)
    /// gives the same bytes as M106, for sparse and dense alpha, inner/outer, knockout/composite/hidden source, blur
    /// 0..3, offsets inside and outside, odd sizes. (The switch is global; the other filter tests stay exact with either
    /// setting, so toggling it here cannot make them fail.)
    #[test]
    fn m107_glow_step_equals_m106() {
        let mut seed = 0x9e37_79b9u32;
        let mut cases = 0;
        for &(w, h) in &[(1usize, 1usize), (5, 3), (16, 8), (141, 47), (348, 138), (37, 9)] {
            let bw = w.div_ceil(4);
            let n = h.div_ceil(4) * bw * 64;
            for density in [0u32, 1, 8, 16] { // 0 = empty, 1 = sparse, 8 = half, 16 = dense (out of 16)
                let mut buf = vec![0u8; n];
                for b in buf.chunks_exact_mut(64) {
                    for p in 0..16 {
                        let r = rnd(&mut seed);
                        if (r & 15) < density {
                            let al = if r & 0x100 != 0 { 255 } else { (r >> 16) as u8 };
                            b[p * 2] = al;
                            b[p * 2 + 1] = ((r >> 8) as u8).min(al);
                            b[32 + p * 2] = ((r >> 24) as u8).min(al);
                            b[32 + p * 2 + 1] = ((r >> 4) as u8).min(al);
                        }
                    }
                }
                for flags in [0u8, 0x22, 0x40, 0x80, 0xa2, 0xc0, 0x60] {
                    for &(blur, dist) in &[(1.0f32, 1.2f32), (1.0, 0.0), (2.0, 1.2), (4.0, -3.0), (1.0, 300.0)] {
                        let g = swf::DropShadowFilter {
                            color: swf::Color { r: 10, g: 200, b: 30, a: 200 },
                            blur_x: swf::Fixed16::from_f32(blur),
                            blur_y: swf::Fixed16::from_f32(blur),
                            angle: swf::Fixed16::from_f32(0.785),
                            distance: swf::Fixed16::from_f32(dist),
                            strength: swf::Fixed8::from_f32(2.0),
                            flags: swf::DropShadowFilterFlags::from_bits_retain(flags | 0x1),
                        };
                        let f = Filter::DropShadowFilter(g);
                        let mut out = [buf.clone(), buf.clone()];
                        for (k, o) in out.iter_mut().enumerate() {
                            M107_GLOW.store(k == 1, Relaxed);
                            let r = m93_filters_tiled(o, w as u32, h as u32, std::slice::from_ref(&f));
                            M107_GLOW.store(true, Relaxed);
                            assert!(r.is_some());
                        }
                        assert!(out[0] == out[1], "{w}x{h} density {density} flags {flags:#x} blur {blur} dist {dist}");
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 6 * 4 * 7 * 5);
    }
}

/// Mission 146 (I1, PC research only, WIIFLASH_M146_FILTER_REPEAT): how often a tile-order filter list gets an input
/// (pixels + size + filters) it already got among the last 64 lists. Prints one line every 200 lists.
#[cfg(not(target_os = "rvl-ios"))]
fn m146_repeat_probe(buf: &[u8], w: u32, h: u32, filt: &[Filter]) {
    use std::sync::Mutex;
    static ST: Mutex<(Vec<u64>, u64, u64, u64, u64)> = Mutex::new((Vec::new(), 0, 0, 0, 0));
    static DIST: Mutex<[u64; 5]> = Mutex::new([0; 5]);
    static SZ: Mutex<[u64; 4]> = Mutex::new([0; 4]);
    if std::env::var_os("WIIFLASH_M146_FILTER_REPEAT").is_none() {
        return;
    }
    let n = crate::texels::tiled_size(w, h).min(buf.len());
    let mut hsh: u64 = 0xcbf29ce484222325 ^ ((w as u64) << 32 | h as u64);
    for c in buf[..n].chunks(8) {
        let mut v = [0u8; 8];
        v[..c.len()].copy_from_slice(c);
        hsh = (hsh ^ u64::from_le_bytes(v)).wrapping_mul(0x100000001b3).rotate_left(29);
    }
    for b in format!("{filt:?}").bytes() {
        hsh = (hsh ^ b as u64).wrapping_mul(0x100000001b3);
    }
    let mut g = ST.lock().unwrap();
    g.1 += 1;
    g.3 += n as u64;
    if let Some(pos) = g.0.iter().rposition(|&x| x == hsh) {
        g.2 += 1;
        g.4 += n as u64;
        let d = g.0.len() - pos; // 1 = the previous distinct input
        let mut dd = DIST.lock().unwrap();
        dd[match d { 1 => 0, 2 => 1, 3..=4 => 2, 5..=16 => 3, _ => 4 }] += 1;
        let mut sz = SZ.lock().unwrap();
        sz[match n { 0..=16384 => 0, 16385..=65536 => 1, 65537..=262144 => 2, _ => 3 }] += n as u64;
        // move to the end (most recent)
        let v = g.0.remove(pos);
        g.0.push(v);
    } else {
        if g.0.len() >= 64 { g.0.remove(0); }
        g.0.push(hsh);
    }
    if g.1 % 200 == 0 {
        println!("m146filt lists {} repeats {} bytes {} repeated bytes {} | distance 1/2/3-4/5-16/17-64 {:?} | repeated bytes by size <=16K/64K/256K/more {:?}",
            g.1, g.2, g.3, g.4, *DIST.lock().unwrap(), *SZ.lock().unwrap());
    }
}

#[cfg(test)]
mod m146_glow_lut_tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    /// Mission 146 (I2): the per-glow colour tables give the same bytes as the per-pixel expressions, every mode, for
    /// pseudo-random tiles, plane values, strengths, colours and alphas (including 0 and 255).
    #[test]
    fn m146_glow_tables_match_per_pixel() {
        let (w, h) = (13usize, 9usize);
        let n = crate::texels::tiled_size(w as u32, h as u32);
        let mut seed = 0x1234_5678u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for round in 0..400 {
            let strength = [0.0f32, 0.5, 1.0, 2.0, 7.3, 255.0][round % 6];
            let ca = [0u32, 1, 128, 254, 255][round % 5];
            let col = [rnd() & 255, rnd() & 255, rnd() & 255];
            let mut lut = [0u32; 256];
            for (v, e) in lut.iter_mut().enumerate() {
                *e = ((v as f32 * strength).min(255.0) as u32) * ca / 255;
            }
            let a: Vec<u8> = (0..w * h).map(|i| if i % 7 == 0 { [0u8, 255][i % 2] } else { rnd() as u8 }).collect();
            let src: Vec<u8> = (0..n).map(|i| if i % 11 == 0 { 255 } else if i % 13 == 0 { 0 } else { rnd() as u8 }).collect();
            for mode in 2..=4u8 {
                let run = |on: bool| {
                    M146_GLOW_LUT.store(on, Relaxed);
                    let mut b = src.clone();
                    match mode {
                        2 => m93_composite::<2>(&mut b, w, h, &a, &lut, col),
                        3 => m93_composite::<3>(&mut b, w, h, &a, &lut, col),
                        _ => m93_composite::<4>(&mut b, w, h, &a, &lut, col),
                    }
                    b
                };
                let (x, y) = (run(true), run(false));
                M146_GLOW_LUT.store(true, Relaxed);
                assert_eq!(x, y, "mode {mode} round {round}");
            }
        }
    }
}
