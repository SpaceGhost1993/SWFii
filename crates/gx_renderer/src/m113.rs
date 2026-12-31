//! Mission 113: the SM63 "render cliff" = glyph coverage (Mission 12 exact-area text smoothing) rebuilt on the CPU for
//! every glyph of text that moves by sub-pixel amounts (text placed in a scrolling level: the cache key holds the
//! sub-pixel phase, so every frame of camera movement is a new key). The rebuild itself is made cheap here, with the
//! SAME floating-point operations in the same order as Mission 12 (bit-identical texels):
//! - `pixel_area` without the per-call zeroing and copying of its two 8-vertex arrays (PowerPC: memset + memcpy calls
//!   per clip stage per pixel);
//! - pixels that are provably outside a triangle (separated by at least `MARGIN` px from it along one of its edges,
//!   tested in f64) are skipped: for them Mission 12's clipping provably ends with no vertex left, i.e. returns exactly
//!   0.0, and adding 0.0 to a coverage sum (never -0.0) changes no bit;
//! - exact inline floor/ceil (no libm calls; same results for every finite input). Rounding of the final alpha stays
//!   the platform's `f32::round` (the PC C runtime's roundf differs from newlib's at 0.49999997, so a private version
//!   could not match Mission 12 on both);
//! - the coverage texture is written in GX tile order directly (no RGBA image + tiling copy), scratch reused;
//! - the cache lookup goes through a bounded hash index instead of a 256-entry scan (same entry found: keys are unique).
//! Switch: `CLIFF` (Wii sd:/wiiflash/m113-cliff-off.txt, PC WIIFLASH_M113_CLIFF_OFF) = the Mission 112 code exactly.
//! PC verify (WIIFLASH_M113_VERIFY): every build is also done the Mission 112 way and the texels compared.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static CLIFF: AtomicBool = AtomicBool::new(true);
pub static VERIFY: AtomicBool = AtomicBool::new(false);

/// Counters since boot (u32, wrapping; Measure Gameplay shows differences over its window).
pub static COV_DRAWS: AtomicU32 = AtomicU32::new(0);
pub static COV_HITS: AtomicU32 = AtomicU32::new(0);
pub static COV_BUILDS: AtomicU32 = AtomicU32::new(0);
pub static COV_FALLBACKS: AtomicU32 = AtomicU32::new(0);
pub static BUILD_US: AtomicU32 = AtomicU32::new(0);
pub static PIXELS_EVAL: AtomicU32 = AtomicU32::new(0);
pub static PIXELS_SKIPPED: AtomicU32 = AtomicU32::new(0);
pub static TEXELS_BUILT: AtomicU32 = AtomicU32::new(0);
pub static CACHE_BYTES: AtomicU32 = AtomicU32::new(0);
pub static CACHE_ENTRIES: AtomicU32 = AtomicU32::new(0);
pub static VERIFY_N: AtomicU32 = AtomicU32::new(0);
pub static VERIFY_DIFF: AtomicU32 = AtomicU32::new(0);

#[inline(always)]
pub fn on() -> bool {
    CLIFF.load(Relaxed)
}

#[inline(always)]
fn add(c: &AtomicU32, n: u32) {
    c.store(c.load(Relaxed).wrapping_add(n), Relaxed);
}
pub(crate) fn count(c: &AtomicU32, n: u32) {
    add(c, n)
}

/// Exact floor for finite f32 (the same value as `f32::floor`, also for -0.0 and |v| >= 2^23).
#[inline(always)]
pub fn floor_exact(v: f32) -> f32 {
    if !(v.abs() < 8_388_608.0) {
        return v;
    }
    let t = (v as i32) as f32;
    if t > v { t - 1.0 } else if t == v { v } else { t }
}

/// Exact ceil for finite f32 (the same value as `f32::ceil`, including -0.0 for -1 < v < 0).
#[inline(always)]
pub fn ceil_exact(v: f32) -> f32 {
    if !(v.abs() < 8_388_608.0) {
        return v;
    }
    let t = (v as i32) as f32;
    if t < v {
        t + 1.0
    } else if t == v {
        v
    } else if t == 0.0 {
        -0.0
    } else {
        t
    }
}

/// Mission 12's `pixel_area` with the same operations in the same order, using two caller-owned vertex buffers
/// (Mission 12 zeroes a fresh 8-vertex array per clip stage and copies it back: memset + memcpy per stage per pixel).
#[inline(always)]
pub fn pixel_area(triangle: [[f32; 2]; 3], x: f32, y: f32, bufs: &mut [[[f32; 2]; 8]; 2]) -> f32 {
    let mut cur = 0usize;
    for i in 0..3 {
        bufs[0][i] = [triangle[i][0] - x, triangle[i][1] - y];
    }
    let mut n = 3usize;
    for (axis, bound, lower) in [(0usize, 0f32, true), (0, 1., false), (1, 0., true), (1, 1., false)] {
        if n == 0 {
            return 0.;
        }
        let [b0, b1] = bufs;
        let (src, dst) = if cur == 0 { (&*b0, b1) } else { (&*b1, b0) };
        let inside = |p: [f32; 2]| if lower { p[axis] >= bound } else { p[axis] <= bound };
        let mut len = 0;
        let mut a = src[n - 1];
        for k in 0..n {
            let b = src[k];
            if inside(a) != inside(b) {
                let t = (bound - a[axis]) / (b[axis] - a[axis]);
                dst[len] = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                len += 1;
            }
            if inside(b) {
                dst[len] = b;
                len += 1;
            }
            a = b;
        }
        cur ^= 1;
        n = len;
    }
    if n < 3 {
        return 0.;
    }
    let p = &bufs[cur];
    let mut area = 0.;
    let mut a = p[n - 1];
    for k in 0..n {
        let b = p[k];
        area += a[0] * b[1] - a[1] * b[0];
        a = b;
    }
    (area.abs() * 0.5).clamp(0., 1.)
}

/// Separation margin (pixels). The clipped polygon's float vertices are within ~1e-4 px of the exact ones (coordinates
/// below 2^8, at most 4 interpolation stages), so a pixel at least this far outside the triangle has every vertex
/// outside the last clip plane and Mission 12 returns exactly 0.0 for it.
pub const MARGIN: f64 = 1.0 / 64.0;

/// Per-triangle edge tests: pixel (x, y) is skipped if c[0]*x + c[1]*y + c[2] < 0 for some edge, i.e. the whole pixel
/// square lies at least MARGIN outside that edge's line (corner nearest the inside used; f64, exact enough).
#[derive(Clone, Copy)]
pub struct Edges {
    pub e: [[f64; 3]; 3],
    pub valid: bool,
}

#[inline(always)]
pub fn edges(t: &[[f32; 2]; 3]) -> Edges {
    let p = [[t[0][0] as f64, t[0][1] as f64], [t[1][0] as f64, t[1][1] as f64], [t[2][0] as f64, t[2][1] as f64]];
    let area2 = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    let mut e = [[0f64; 3]; 3];
    // Degenerate or near-degenerate triangles: no skipping (every pixel computed as in Mission 12).
    if !(area2.abs() > 1e-6) {
        return Edges { e, valid: false };
    }
    let s = if area2 > 0. { 1. } else { -1. };
    for i in 0..3 {
        let (a, b) = (p[i], p[(i + 1) % 3]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let len = (ex * ex + ey * ey).sqrt();
        // inside value v(q) = s * (ex*(qy-ay) - ey*(qx-ax)) >= 0 inside; v = cx*qx + cy*qy + c0
        let (cx, cy) = (-s * ey, s * ex);
        let c0 = s * (ey * a[0] - ex * a[1]);
        // maximum over the pixel square's corners, plus the margin
        e[i] = [cx, cy, c0 + cx.max(0.) + cy.max(0.) + MARGIN * len];
    }
    Edges { e, valid: true }
}

impl Edges {
    /// True if the pixel square [x, x+1] x [y, y+1] is at least MARGIN outside one edge (=> Mission 12 area 0.0).
    #[inline(always)]
    pub fn outside(&self, x: f64, y: f64) -> bool {
        self.valid && self.e.iter().any(|c| c[0] * x + c[1] * y + c[2] < 0.)
    }
}

/// Reused build buffers (bounded: 4096 points = 32 KiB, 4096 coverage values = 16 KiB; Mission 12's limits).
#[derive(Default)]
pub struct Scratch {
    pub points: Vec<[f32; 2]>,
    pub coverage: Vec<f32>,
    /// AREA path: accumulation cells ((w + 2) x h f64, at most 34 KiB) and per-triangle pixel boxes (built only when a
    /// texel needs the exact path; at most 8192 x 8 B).
    pub acc: Vec<f64>,
    pub boxes: Vec<[u16; 4]>,
    /// Mission 115: directed-edge keys of the outline accumulation (at most 3 x 8192 x 4 B).
    pub keys: Vec<u32>,
    /// Mission 115: per-triangle `edges()` of the exact path, built once per build with `boxes` (only for builds of
    /// at most EDGE_CACHE_TRIS triangles: at most 1024 x 80 B; larger builds compute them per texel as before).
    pub edges: Vec<Edges>,
}

/// Mission 156 (A1): empties `v` and makes room for `n` values, or says no (never fatal). Asks for exactly `n`, and gives
/// the old block back first: a grown list never holds two blocks at once.
pub fn room<T>(v: &mut Vec<T>, n: usize) -> bool {
    v.clear();
    if v.capacity() >= n {
        return true;
    }
    *v = Vec::new();
    let ok = !refuse_now(n * std::mem::size_of::<T>()) && v.try_reserve_exact(n).is_ok();
    if !ok {
        refused();
    }
    ok
}
/// Work lists of the glyph builder that were refused (the glyph was still drawn, see coverage_image_m113).
pub static REFUSED: AtomicU32 = AtomicU32::new(0);
#[cold]
pub fn refused() {
    REFUSED.fetch_add(1, Relaxed);
}
/// Unit tests: requests of at least this many bytes are refused (0 = none).
#[cfg(test)]
pub static TEST_REFUSE: AtomicU32 = AtomicU32::new(0);
#[cfg(test)]
fn refuse_now(b: usize) -> bool {
    let l = TEST_REFUSE.load(Relaxed);
    l != 0 && b >= l as usize
}
#[cfg(not(test))]
#[inline(always)]
fn refuse_now(_b: usize) -> bool {
    false
}

/// Largest triangle count whose exact-path edges are cached (see Scratch::edges).
pub const EDGE_CACHE_TRIS: usize = 1024;

/// Small multiplicative hasher for the glyph-coverage index (keys are a few integers).
#[derive(Default, Clone, Copy)]
pub struct KeyHasher(u64);
impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_u32(&mut self, v: u32) {
        self.write_u64(v as u64)
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64)
    }
}
pub type KeyIndex<K> = std::collections::HashMap<K, usize, std::hash::BuildHasherDefault<KeyHasher>>;

/// Mission 113, second stage (switch `AREA`, Wii sd:/wiiflash/m113-area-off.txt, PC WIIFLASH_M113_AREA_OFF): the
/// coverage of a glyph mesh by signed-area accumulation in f64 (each triangle's three edges, oriented consistently,
/// add their exact trapezoid areas to the cells they cross; a running sum along each row then gives, per pixel, the sum
/// of the triangle/pixel intersection areas = Mission 12's sum in exact arithmetic). Cost is proportional to the edge
/// lengths plus one pass over the texels, instead of (pixels in each triangle's box) x (four clip stages with
/// divisions). Mission 12's bytes are kept: a texel whose alpha (coverage x colour alpha) lies within `tol` of a
/// rounding boundary (k + 0.5) is computed again exactly as Mission 12 does (f32 clipping, triangle order, platform
/// round). Elsewhere both round to the same byte because they differ by far less than `tol` (DELTA; the largest
/// difference is measured on the fuzz meshes and on every build in PC verify mode).
pub static AREA: AtomicBool = AtomicBool::new(true);
pub static AREA_EXACT_TEXELS: AtomicU32 = AtomicU32::new(0);
/// Largest |Mission 12 sum - accumulated area| seen in PC verify mode, in 1e-9 coverage units.
pub static AREA_MAX_ERR_NANO: AtomicU32 = AtomicU32::new(0);
/// Coverage units: a texel is recomputed exactly when its alpha is within a * DELTA + 1e-3 of k + 0.5.
pub const DELTA: f64 = 2.0e-4;

#[inline(always)]
pub fn area_on() -> bool {
    AREA.load(Relaxed)
}

/// Exact f64 floor / ceil without a library call for |x| < 2^31 (i32 truncation: one fctiwz on the Wii; exact there);
/// anything else (larger, infinite, NaN) uses the library, so the result equals floor/ceil for every input.
#[inline(always)]
pub fn floor64(x: f64) -> f64 {
    if !(x.abs() < 2147483647.0) {
        return x.floor();
    }
    let t = x as i32 as f64;
    if t > x { t - 1.0 } else { t }
}
#[inline(always)]
pub fn ceil64(x: f64) -> f64 {
    if !(x.abs() < 2147483647.0) {
        return x.ceil();
    }
    let t = x as i32 as f64;
    if t < x { t + 1.0 } else { t }
}

/// Mission 115 (O2.a, with OUTLINE's switch): floor of 0 <= v <= 256 without an f64 <-> integer conversion (on the
/// Broadway each conversion is a store + load round trip with a load-hit-store stall). Adding and subtracting
/// 1.5 * 2^52 rounds v to the nearest integer exactly (|v| < 2^51); one compare turns that into floor. Equal to
/// `f64::floor` for every v in [0, 2^51) (unit test).
pub static FLOOR_REG: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn floor_small(v: f64) -> f64 {
    const M: f64 = 6_755_399_441_055_744.0;
    let r = (v + M) - M; // not folded: IEEE rounding is observable (no fast-math)
    if r > v { r - 1.0 } else { r }
}

/// Adds the signed area of the directed segment p0 -> p1 to `acc` (row stride `stride`, `h` rows); a closed,
/// consistently oriented outline then has, after a running sum along each row, its covered area per pixel.
#[inline(always)]
fn acc_line(acc: &mut [f64], stride: usize, h: usize, p0: [f64; 2], p1: [f64; 2]) -> bool {
    if p0[1] == p1[1] {
        return true;
    }
    let (dir, p0, p1) = if p0[1] < p1[1] { (1.0, p0, p1) } else { (-1.0, p1, p0) };
    let dxdy = (p1[0] - p0[0]) / (p1[1] - p0[1]);
    let mut x = p0[0];
    if p0[1] < 0.0 {
        x -= p0[1] * dxdy;
    }
    let y0 = p0[1].max(0.0) as usize;
    let yend = (ceil64(p1[1]).max(0.0) as usize).min(h);
    // Mission 114 (O1a evidence): edges and row steps of the area accumulation (one counter update per edge)
    crate::m114::count(&crate::m114::ROW_STEPS, yend.saturating_sub(y0) as u32);
    crate::m114::count(&crate::m114::EDGES, 1);
    for y in y0..yend {
        let line = y * stride;
        let dy = ((y + 1) as f64).min(p1[1]) - (y as f64).max(p0[1]);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
        let x0floor = floor64(x0);
        let x0i = x0floor as isize;
        let x1ceil = ceil64(x1);
        let x1i = x1ceil as isize;
        if x0i < 0 || x1i as usize + 1 >= stride {
            // outside the padded box: cannot happen for points inside it; the caller then uses the exact path
            return false;
        }
        let (x0i, x1i) = (x0i as usize, x1i as usize);
        if x1i <= x0i + 1 {
            let xmf = 0.5 * (x + xnext) - x0floor;
            acc[line + x0i] += d - d * xmf;
            acc[line + x0i + 1] += d * xmf;
        } else {
            let s = 1.0 / (x1 - x0);
            let x0f = x0 - x0floor;
            let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
            let x1f = x1 - x1ceil + 1.0;
            let am = 0.5 * s * x1f * x1f;
            acc[line + x0i] += d * a0;
            if x1i == x0i + 2 {
                acc[line + x0i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - x0f);
                acc[line + x0i + 1] += d * (a1 - a0);
                for xi in x0i + 2..x1i - 1 {
                    acc[line + xi] += d * s;
                }
                let a2 = a1 + (x1i - x0i - 3) as f64 * s;
                acc[line + x1i - 1] += d * (1.0 - a2 - am);
            }
            acc[line + x1i] += d * am;
        }
        x = xnext;
    }
    true
}

/// Adds one triangle (any winding) to `acc` with positive orientation.
#[inline(always)]
pub fn acc_triangle(acc: &mut [f64], stride: usize, h: usize, t: &[[f32; 2]; 3]) -> bool {
    let p = [[t[0][0] as f64, t[0][1] as f64], [t[1][0] as f64, t[1][1] as f64], [t[2][0] as f64, t[2][1] as f64]];
    let area2 = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    let q = if area2 > 0.0 { [p[0], p[2], p[1]] } else { p };
    acc_line(acc, stride, h, q[0], q[1]) & acc_line(acc, stride, h, q[1], q[2]) & acc_line(acc, stride, h, q[2], q[0])
}

/// Mission 115 (O2.a): outline-only accumulation (switch m115-glyph-off.txt = Mission 114: every triangle's three
/// edges). Each triangle, oriented as `acc_triangle` orients it, gives three directed edges between vertex indices; an
/// edge used in both directions (an interior edge of the triangulation) adds +area and -area, so the pairs cancel and
/// only the net edges are accumulated (the outline: about a third of the edges of a tessellated glyph). The result
/// differs from the triangle sum only by f64 rounding (~1e-12 coverage), far inside `DELTA`, and texels near a rounding
/// boundary are recomputed exactly either way, so the bytes are the same (checked by the M113 verify mode).
pub static OUTLINE: AtomicBool = AtomicBool::new(true);
/// Edges accumulated / edges cancelled by the outline path.
pub static OUTLINE_EDGES: AtomicU32 = AtomicU32::new(0);
pub static OUTLINE_CANCELLED: AtomicU32 = AtomicU32::new(0);

/// Adds all triangles of `idx` (indices into `points`, every index < 4096) to `acc`; see OUTLINE.
pub fn acc_outline(acc: &mut [f64], stride: usize, h: usize, points: &[[f32; 2]], idx: &[u16], keys: &mut Vec<u32>) -> bool {
    keys.clear();
    for tri in idx.chunks_exact(3) {
        let (i0, i1, i2) = (tri[0] as u32, tri[1] as u32, tri[2] as u32);
        let t = [points[i0 as usize], points[i1 as usize], points[i2 as usize]];
        let p = [[t[0][0] as f64, t[0][1] as f64], [t[1][0] as f64, t[1][1] as f64], [t[2][0] as f64, t[2][1] as f64]];
        let area2 = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
        let q = if area2 > 0.0 { [i0, i2, i1] } else { [i0, i1, i2] };
        for (a, b) in [(q[0], q[1]), (q[1], q[2]), (q[2], q[0])] {
            if a == b {
                continue; // a zero-length edge adds nothing
            }
            // key = (low index, high index, direction): low -> high = 0, high -> low = 1
            keys.push(if a < b { (a << 13 | b) << 1 } else { (b << 13 | a) << 1 | 1 });
        }
    }
    keys.sort_unstable();
    let (mut ok, mut n_acc, mut n_cancel) = (true, 0u32, 0u32);
    let mut i = 0;
    while i < keys.len() {
        let pair = keys[i] >> 1;
        let mut net = 0i32;
        let mut j = i;
        while j < keys.len() && keys[j] >> 1 == pair {
            net += if keys[j] & 1 == 0 { 1 } else { -1 };
            j += 1;
        }
        n_cancel += (j - i) as u32 - net.unsigned_abs();
        let (lo, hi) = ((pair >> 13) as usize, (pair & 0x1fff) as usize);
        let (a, b) = if net > 0 { (lo, hi) } else { (hi, lo) };
        let (pa, pb) = ([points[a][0] as f64, points[a][1] as f64], [points[b][0] as f64, points[b][1] as f64]);
        for _ in 0..net.unsigned_abs() {
            ok &= acc_line(acc, stride, h, pa, pb);
            n_acc += 1;
        }
        i = j;
    }
    count_edges(n_acc, n_cancel);
    ok
}

#[inline(never)]
fn count_edges(n_acc: u32, n_cancel: u32) {
    OUTLINE_EDGES.fetch_add(n_acc, Relaxed);
    OUTLINE_CANCELLED.fetch_add(n_cancel, Relaxed);
}

/// Alpha byte from an accumulated coverage, or None when it is within `tol` of a rounding boundary (=> exact path).
#[inline(always)]
pub fn area_byte(cov: f64, a: f64, tol: f64) -> Option<u8> {
    let v = cov.clamp(0.0, 1.0) * a;
    let fl = if FLOOR_REG.load(Relaxed) { floor_small(v) } else { floor64(v) };
    let fr = v - fl;
    if (fr - 0.5).abs() <= tol {
        return None;
    }
    Some((if fr > 0.5 { fl + 1.0 } else { fl }) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rng(s: &mut u64) -> f32 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        (*s >> 40) as f32 / (1u64 << 24) as f32
    }
    #[test]
    fn m115_floor_small_matches_library() {
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut vals = vec![0.0, 0.5, 1.0, 254.5, 255.0, 255.5, 256.0, 0.49999999999999994, 1.0 - 1e-16, 127.5, 2.5, 3.5];
        for k in 0..=256 * 64 { vals.push(k as f64 / 64.0); vals.push(k as f64 / 64.0 + 1e-13); vals.push((k as f64 / 64.0 - 1e-13).max(0.0)); }
        for _ in 0..4_000_000 {
            s ^= s << 13; s ^= s >> 7; s ^= s << 17;
            vals.push((s >> 11) as f64 / (1u64 << 53) as f64 * 256.0);
        }
        for v in vals {
            assert_eq!(floor_small(v).to_bits(), v.floor().to_bits(), "{v:e}");
        }
    }

    #[test]
    fn floor64_ceil64_match_library() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut vals = vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 2147483646.5, -2147483646.5, 2147483647.5, -2147483648.5, 3e9 + 0.5, 0.0, -0.0, 0.5, -0.5, 1.0, -1.0, 0.999999999, -0.999999999, 254.5, 255.0, 255.49999,
            1e-300, -1e-300, 4503599627370495.5, -4503599627370495.5, 1e15 + 0.25, -1e15 - 0.25];
        for _ in 0..2_000_000 {
            s ^= s << 13; s ^= s >> 7; s ^= s << 17;
            let m = (s >> 11) as f64 / (1u64 << 53) as f64;
            let k = (s & 0x3f) as i32 - 20;
            vals.push((m - 0.5) * 2f64.powi(k));
            vals.push(((s >> 20) % 4096) as f64 / 8.0 - 256.0);
        }
        for v in vals {
            assert_eq!(floor64(v).to_bits() & !(1 << 63), v.floor().to_bits() & !(1 << 63), "floor {v:e}");
            assert_eq!(ceil64(v).to_bits() & !(1 << 63), v.ceil().to_bits() & !(1 << 63), "ceil {v:e}");
            if !v.is_nan() {
                assert_eq!(floor64(v), v.floor());
                assert_eq!(ceil64(v), v.ceil());
            } else {
                assert!(floor64(v).is_nan() && ceil64(v).is_nan());
            }
        }
    }

    #[test]
    fn floor_ceil_exact() {
        let mut s = 0x1234_5678_9abc_def1u64;
        let specials = [0.0f32, -0.0, 0.5, -0.5, 1.0, -1.0, 0.49999997, 1.5, 2.5, -2.5, 8388607.5, -8388607.5, 8388608.0,
            -8388608.0, 1e9, -1e9, 1e-30, -1e-30, 254.5, 255.0, 127.49999, f32::MIN_POSITIVE, -f32::MIN_POSITIVE];
        let mut vals: Vec<f32> = specials.to_vec();
        for _ in 0..2_000_000 {
            let r = rng(&mut s);
            let e = (rng(&mut s) * 40.0) as i32 - 20;
            let v = (r - 0.5) * 2f32.powi(e);
            vals.push(v);
            vals.push(f32::from_bits((s >> 11) as u32 & 0x7f7f_ffff | ((s as u32) & 0x8000_0000)));
        }
        for v in vals {
            if !v.is_finite() { continue; }
            assert_eq!(floor_exact(v).to_bits(), v.floor().to_bits(), "floor {v:e}");
            assert_eq!(ceil_exact(v).to_bits(), v.ceil().to_bits(), "ceil {v:e}");
        }
    }
    #[test]
    fn pixel_area_bit_identical_and_skips_only_zeros() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut bufs = [[[0f32; 2]; 8]; 2];
        let (mut skipped, mut total) = (0u64, 0u64);
        for case in 0..60_000 {
            // random triangles of glyph-like sizes (thin slivers included), random positions within 0..64
            let sc = if case % 3 == 0 { 40.0 } else if case % 3 == 1 { 6.0 } else { 1.5 };
            let base = [rng(&mut s) * 60.0, rng(&mut s) * 60.0];
            let mut t = [[0f32; 2]; 3];
            for v in &mut t {
                *v = [base[0] + (rng(&mut s) - 0.5) * sc, base[1] + (rng(&mut s) - 0.5) * sc];
            }
            if case % 7 == 0 {
                t[2] = [t[0][0] + (t[1][0] - t[0][0]) * 0.5 + rng(&mut s) * 1e-3, t[0][1] + (t[1][1] - t[0][1]) * 0.5];
            }
            let ed = edges(&t);
            let x0 = t.iter().map(|v| v[0]).fold(f32::INFINITY, f32::min).floor().max(0.) as u32;
            let y0 = t.iter().map(|v| v[1]).fold(f32::INFINITY, f32::min).floor().max(0.) as u32;
            let x1 = t.iter().map(|v| v[0]).fold(f32::NEG_INFINITY, f32::max).ceil() as u32;
            let y1 = t.iter().map(|v| v[1]).fold(f32::NEG_INFINITY, f32::max).ceil() as u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let old = crate::glyph_coverage::pixel_area(t, x as f32, y as f32);
                    let new = pixel_area(t, x as f32, y as f32, &mut bufs);
                    assert_eq!(old.to_bits(), new.to_bits(), "case {case} {t:?} at {x},{y}");
                    total += 1;
                    if ed.outside(x as f64, y as f64) {
                        skipped += 1;
                        assert_eq!(old.to_bits(), 0f32.to_bits(), "skipped nonzero: case {case} {t:?} at {x},{y}: {old:e}");
                    }
                }
            }
        }
        assert!(skipped > total / 10, "skipped {skipped} of {total}");
    }

    /// Random glyph-like meshes: star polygons triangulated as fans (thin triangles, shared edges) and random soups;
    /// compares Mission 12's f32 per-pixel sums with the accumulated f64 areas (max error) and the hybrid bytes with
    /// Mission 12's bytes (must be identical).
    #[test]
    fn area_accumulation_matches_mission12() {
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut bufs = [[[0f32; 2]; 8]; 2];
        let (mut max_err, mut texels, mut exact) = (0f64, 0u64, 0u64);
        for case in 0..6000 {
            let (w, h) = (24usize + (case % 5) * 8, 24usize + (case % 3) * 8);
            let mut tris: Vec<[[f32; 2]; 3]> = Vec::new();
            let c = [1.5 + rng(&mut s) * (w as f32 - 3.0), 1.5 + rng(&mut s) * (h as f32 - 3.0)];
            if case % 2 == 0 {
                let n = 5 + (rng(&mut s) * 20.0) as usize;
                let mut pts = Vec::new();
                for k in 0..n {
                    let ang = k as f32 / n as f32 * 6.2831855 + rng(&mut s) * 0.2;
                    let r = 0.3 + rng(&mut s) * 9.0;
                    pts.push([(c[0] + r * ang.cos()).clamp(1.0, w as f32 - 1.0), (c[1] + r * ang.sin()).clamp(1.0, h as f32 - 1.0)]);
                }
                for k in 0..n {
                    tris.push([c, pts[k], pts[(k + 1) % n]]);
                }
            } else {
                for _ in 0..(1 + (rng(&mut s) * 12.0) as usize) {
                    let sc = if rng(&mut s) < 0.5 { 2.0 } else { 12.0 };
                    let mut t = [[0f32; 2]; 3];
                    for v in &mut t {
                        *v = [(c[0] + (rng(&mut s) - 0.5) * sc).clamp(1.0, w as f32 - 1.0), (c[1] + (rng(&mut s) - 0.5) * sc).clamp(1.0, h as f32 - 1.0)];
                    }
                    tris.push(t);
                }
            }
            let stride = w + 2;
            let mut acc = vec![0f64; stride * h];
            let mut m12 = vec![0f32; w * h];
            for t in &tris {
                acc_triangle(&mut acc, stride, h, t);
                let x0 = t.iter().map(|v| v[0]).fold(f32::INFINITY, f32::min).floor().max(0.) as u32;
                let y0 = t.iter().map(|v| v[1]).fold(f32::INFINITY, f32::min).floor().max(0.) as u32;
                let x1 = t.iter().map(|v| v[0]).fold(f32::NEG_INFINITY, f32::max).ceil().min(w as f32) as u32;
                let y1 = t.iter().map(|v| v[1]).fold(f32::NEG_INFINITY, f32::max).ceil().min(h as f32) as u32;
                for y in y0..y1 {
                    for x in x0..x1 {
                        m12[y as usize * w + x as usize] += pixel_area(*t, x as f32, y as f32, &mut bufs);
                    }
                }
            }
            for a in [255u8, 254, 200, 128, 77, 1] {
                let tol = a as f64 * DELTA + 1e-3;
                for y in 0..h {
                    let mut run = 0f64;
                    for x in 0..w {
                        run += acc[y * stride + x];
                        let want = m12[y * w + x];
                        if a == 255 {
                            max_err = max_err.max((run - want as f64).abs());
                        }
                        let m12_byte = (want.clamp(0., 1.) * a as f32).round() as u8;
                        texels += 1;
                        match area_byte(run, a as f64, tol) {
                            Some(b) => assert_eq!(b, m12_byte, "case {case} a {a} at {x},{y}: acc {run} m12 {want}"),
                            None => exact += 1,
                        }
                    }
                }
            }
        }
        println!("area: max |m12 - acc| {max_err:e}; texels {texels}, recomputed exactly {exact}");
        assert!(max_err < DELTA / 20.0, "max error {max_err:e} too close to DELTA");
    }
}
