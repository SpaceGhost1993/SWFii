//! Mission 114: moving text without per-frame glyph rebuilds, plus the glyph-path step timers.
//!
//! Mission 12 glyph coverage (16:9) is cached per exact sub-pixel phase. Text that scrolls with a camera by fractions of a
//! pixel gets a new phase every frame, so before Mission 114 every moving glyph was rebuilt on the CPU and uploaded
//! (DCFlushRange + GX_InvVtxCache + GX_InvalidateTexAll per rebuild) in every frame.
//!
//! TEXT (default on; Wii SD:/wiiflash/m114-text-off.txt or m114-off.txt = Mission 113 exactly; PC WIIFLASH_M114_TEXT_OFF):
//! - Coverage textures are built exactly as in Mission 113. Mission 12's box already has a one-texel border of zero
//!   coverage around the glyph (floor - 1 / ceil + 1) whose texels carry the glyph colour, so a shift of less than one
//!   pixel keeps every covered texel inside the texture and bilinear filtering cannot darken edges. Exact draws are
//!   unchanged (the same texture, quad and point sampling as Mission 113).
//! - A draw whose exact phase is cached is drawn exactly (Mission 113 hit).
//! - A draw whose exact phase is not cached, whose glyph (same shape, draw, linear transform and 16:9 scale) is cached
//!   at another phase that was not built exactly in this frame, and whose glyph was drawn in the previous frame within
//!   8-16 EFB pixels of this position (POS_CELL grid, 3x3 cells), is MOVING text. Text that appears (nothing of
//!   that glyph near it in the previous frame) is built exactly. A moving draw is drawn with the exact
//!   coverage at the nearest 1/Q-pixel phase (Q = 4: cached, or built exactly, at most Q_BUDGET builds per frame), like
//!   an exact hit at that phase: the glyph lands at most 1/(2Q) pixel from its true position, its pixels are an exact
//!   rendering of that position. A moving glyph needs at most Q*Q phase builds in total instead of one per frame.
//! - Over the per-frame budget (a burst of new moving glyphs), the newest cached phase is drawn shifted by the sub-pixel
//!   difference with bilinear filtering (GX_LINEAR) for that frame.
//! - Text that stops: a key drawn as moving text in the previous frame and requested again at the same exact phase is
//!   rebuilt exactly (at most STILL_BUDGET per frame; the rest stays on the moving path for another frame). Still text
//!   is therefore exact from the second frame after it stops.
//! - First sight of a glyph, new text, and a second instance of a glyph built in this same frame, are built exactly.
//!   Known limit: a glyph that appears within that distance of the same glyph drawn in the previous frame (for example
//!   a changing digit of a counter next to the same digit) takes the moving path for that frame (<= 1/(2Q) pixel).
//!   Text moving faster than the neighbourhood per frame is built exactly every frame (the Mission 113 behaviour).
//! The largest per-texel difference of an approximated draw against the exact coverage at its phase is measured in PC
//! verify mode (WIIFLASH_M113_VERIFY) and reported.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static TEXT: AtomicBool = AtomicBool::new(true);
/// Exact rebuilds of stopped text per frame.
pub const STILL_BUDGET: u32 = 24;
/// Keys remembered from one frame to the next (hashes; each set at most this many).
pub const SEEN_CAP: usize = 512;
/// Glyph positions remembered from one frame to the next (family hash + POS_CELL cell; each set at most this many).
pub const POS_CAP: usize = 4096;
pub const POS_CELL: f32 = 8.0;

/// Phase quantisation of moving text (1/Q pixel; 0 = bilinear shift only) and exact quantised builds per frame.
pub static Q: AtomicU32 = AtomicU32::new(4);
/// 16 builds = about 3 ms on the Wii at the Mission 113 cost of ~180 us per glyph build (owner's export 10).
pub const Q_BUDGET: u32 = 16;
/// Glyph cache bound while TEXT is on (Mission 113: 256 entries / 256 KiB, kept when TEXT is off; shrunk back to that
/// under memory pressure by m94_reclaim).
pub static CACHE_KIB: AtomicU32 = AtomicU32::new(768);
pub static CACHE_ENTRIES: AtomicU32 = AtomicU32::new(1536);
pub static Q_HITS: AtomicU32 = AtomicU32::new(0);
pub static Q_BUILDS: AtomicU32 = AtomicU32::new(0);
pub static RELEASED_KIB: AtomicU32 = AtomicU32::new(0);
pub static APPROX: AtomicU32 = AtomicU32::new(0);
pub static STILL_BUILDS: AtomicU32 = AtomicU32::new(0);
pub static DEFERRED: AtomicU32 = AtomicU32::new(0);
pub static SEEN_FULL: AtomicU32 = AtomicU32::new(0);
/// Misses of a cached glyph that were treated as new text (no draw of that glyph nearby in the previous frame).
pub static NEW_TEXT: AtomicU32 = AtomicU32::new(0);
/// Step timers of a rebuild (microseconds): coverage image, upload (DmaBuf + cache flush), eviction scans.
pub static T_IMAGE: AtomicU32 = AtomicU32::new(0);
pub static T_UPLOAD: AtomicU32 = AtomicU32::new(0);
pub static T_EVICT: AtomicU32 = AtomicU32::new(0);
/// Cache flushes issued by glyph rebuilds (each = DCFlushRange + GX_InvVtxCache + GX_InvalidateTexAll on the Wii).
pub static FLUSHES: AtomicU32 = AtomicU32::new(0);
/// Area accumulation work of glyph builds (O1a evidence): edges and row steps (crate::m113::acc_line).
pub static EDGES: AtomicU32 = AtomicU32::new(0);
pub static ROW_STEPS: AtomicU32 = AtomicU32::new(0);
/// PC verify (WIIFLASH_M113_VERIFY) of the moving-text draws against the exact coverage at the true phase:
/// [0] = quantised-phase draws, [1] = bilinear fallback draws.
pub struct VStats { pub n: AtomicU32, pub max: AtomicU32, pub texels: AtomicU32, pub gt8: AtomicU32, pub gt32: AtomicU32, pub sum: AtomicU32 }
const VZ: VStats = VStats { n: AtomicU32::new(0), max: AtomicU32::new(0), texels: AtomicU32::new(0), gt8: AtomicU32::new(0), gt32: AtomicU32::new(0), sum: AtomicU32::new(0) };
pub static V: [VStats; 2] = [VZ, VZ];

#[inline(always)]
pub fn text_on() -> bool {
    TEXT.load(Relaxed)
}

#[inline(always)]
pub fn count(c: &AtomicU32, n: u32) {
    c.store(c.load(Relaxed).wrapping_add(n), Relaxed);
}

pub type Seen = std::collections::HashSet<u64, std::hash::BuildHasherDefault<crate::m113::KeyHasher>>;

/// Per-backend state of the moving-text path.
#[derive(Default)]
pub struct State {
    pub frame: u64,
    pub prev: Seen,
    pub cur: Seen,
    pub budget: u32,
    pub qbudget: u32,
    pub prev_pos: Seen,
    pub cur_pos: Seen,
    /// The last m114_moving call chose an exact build of stopped text (counted when the build succeeds).
    pub still_pending: bool,
}

#[inline(always)]
fn pos_hash(fam: u64, cx: i32, cy: i32) -> u64 {
    (fam ^ ((cx as u32 as u64) << 32 | cy as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)).rotate_left(17).wrapping_mul(0xff51_afd7_ed55_8ccd)
}

impl State {
    /// Called on every glyph miss: at the first miss of a new frame, this frame's set becomes the previous one.
    #[inline]
    pub fn rotate(&mut self, frame: u64) {
        if self.frame != frame {
            // more than one frame since the last miss: nothing approximated last frame can be "still" now
            if self.frame + 1 == frame {
                std::mem::swap(&mut self.prev, &mut self.cur);
                std::mem::swap(&mut self.prev_pos, &mut self.cur_pos);
            } else {
                self.prev.clear();
                self.prev_pos.clear();
            }
            self.cur.clear();
            self.cur_pos.clear();
            self.budget = STILL_BUDGET;
            self.qbudget = Q_BUDGET;
            self.frame = frame;
        }
    }
    /// Every glyph-coverage draw (hit or miss) of the frame: its glyph family near EFB position (x, y) (whole pixels:
    /// the draw's floored translation).
    #[inline]
    pub fn note_draw(&mut self, fam: u64, x: f32, y: f32) {
        if self.cur_pos.len() < POS_CAP {
            self.cur_pos.insert(pos_hash(fam, cell(x), cell(y)));
        } else {
            count(&SEEN_FULL, 1);
        }
    }
    /// Was this glyph drawn near (x, y) in the previous frame?
    pub fn was_near(&self, fam: u64, x: f32, y: f32) -> bool {
        let (cx, cy) = (cell(x), cell(y));
        (-1..=1).any(|dy| (-1..=1).any(|dx| self.prev_pos.contains(&pos_hash(fam, cx + dx, cy + dy))))
    }
    pub fn remember(&mut self, h: u64) {
        if self.cur.len() < SEEN_CAP {
            self.cur.insert(h);
        } else {
            count(&SEEN_FULL, 1);
        }
    }
    /// Memory pressure: drop the sets (a stopped glyph is then rebuilt one frame later than it would be).
    pub fn release(&mut self) {
        self.prev = Seen::default();
        self.cur = Seen::default();
        self.prev_pos = Seen::default();
        self.cur_pos = Seen::default();
    }
}

/// Alpha of a tiled RGBA8 image at texel (x, y), 0 outside.
pub fn alpha_at(data: &[u8], w: u32, h: u32, x: i32, y: i32) -> f32 {
    if x < 0 || y < 0 || x as u32 >= w || y as u32 >= h {
        return 0.0;
    }
    let (x, y) = (x as u32, y as u32);
    let bw = w.next_multiple_of(4) / 4;
    data[((((y / 4) * bw + x / 4) * 64) + ((y % 4) * 4 + x % 4) * 2) as usize] as f32
}

/// PC verify of one approximated draw: `exact` = the exact coverage at the drawn phase (bounds `be`, EFB pixels relative
/// to the draw's integer origin); `padded` = the cached texture (bounds `bc`, built at the phase `dx`/`dy` EFB pixels
/// away). Samples the cached texture bilinearly at every EFB pixel centre of the shifted quad (as the GPU and the PC
/// device do) and compares with the exact alpha (0 outside `be`).
pub fn verify(v: &VStats, exact: Option<(&[u8], u32, u32, [f32; 4])>, padded: &[u8], pw: u32, ph: u32, bc: [f32; 4], dx: f32, dy: f32) {
    let (x0, y0) = (bc[0] + dx, bc[1] + dy);
    let (x1, y1) = (x0 + pw as f32, y0 + ph as f32);
    let (mut max, mut n, mut gt8, mut gt32, mut sum) = (0u32, 0u32, 0u32, 0u32, 0u64);
    let (px0, py0) = ((x0 - 1.0).floor() as i32, (y0 - 1.0).floor() as i32);
    let (px1, py1) = ((x1 + 1.0).ceil() as i32, (y1 + 1.0).ceil() as i32);
    for py in py0..py1 {
        for px in px0..px1 {
            let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
            let approx = if cx >= x0 && cx < x1 && cy >= y0 && cy < y1 {
                let (fx, fy) = (cx - x0 - 0.5, cy - y0 - 0.5);
                let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
                let (ax, ay) = (fx - ix as f32, fy - iy as f32);
                let a = |x: i32, y: i32| alpha_at(padded, pw, ph, x.clamp(0, pw as i32 - 1), y.clamp(0, ph as i32 - 1));
                let top = a(ix, iy) * (1.0 - ax) + a(ix + 1, iy) * ax;
                let bot = a(ix, iy + 1) * (1.0 - ax) + a(ix + 1, iy + 1) * ax;
                (top * (1.0 - ay) + bot * ay).round()
            } else {
                0.0
            };
            let ex = match exact {
                Some((d, w, h, be)) => alpha_at(d, w, h, px - be[0] as i32, py - be[1] as i32),
                None => 0.0,
            };
            let diff = (approx - ex).abs() as u32;
            max = max.max(diff);
            n += 1;
            sum += diff as u64;
            if diff > 8 {
                gt8 += 1;
            }
            if diff > 32 {
                gt32 += 1;
            }
        }
    }
    count(&v.n, 1);
    v.max.fetch_max(max, Relaxed);
    count(&v.texels, n);
    count(&v.gt8, gt8);
    count(&v.gt32, gt32);
    count(&v.sum, sum.min(u32::MAX as u64) as u32);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotate_keeps_only_the_previous_frame() {
        let mut s = State::default();
        s.rotate(1);
        s.remember(5);
        s.rotate(2);
        assert!(s.prev.contains(&5) && s.cur.is_empty() && s.budget == STILL_BUDGET);
        s.rotate(4); // a frame without misses in between: nothing is "still"
        assert!(s.prev.is_empty());
        for i in 0..(SEEN_CAP as u64 + 10) {
            s.remember(i);
        }
        assert_eq!(s.cur.len(), SEEN_CAP);
        s.note_draw(77, 100.0, 50.0);
        assert!(!s.was_near(77, 100.0, 50.0), "only the previous frame counts");
        s.rotate(5);
        assert!(s.was_near(77, 100.5, 50.25) && s.was_near(77, 108.0, 44.0) && !s.was_near(78, 100.0, 50.0));
        assert!(!s.was_near(77, 120.0, 50.0) && !s.was_near(77, 100.0, 69.0), "a line of text 19 px away = new text");
    }
    #[test]
    fn cell_is_floor_of_an_eighth() {
        for x in -100..=100 {
            assert_eq!(super::cell(x as f32), (x as f32 / super::POS_CELL).floor() as i32, "{x}");
        }
    }

    #[test]
    fn zero_shift_reproduces_the_texture() {
        let (w, h) = (6u32, 4u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[1, 2, 3, (i * 37 % 256) as u8]);
        }
        let img = crate::texels::TexImage::from_rgba(&rgba, w, h).unwrap();
        let v = VZ;
        verify(&v, Some((img.data.as_slice(), w, h, [3.0, 2.0, 9.0, 6.0])), img.data.as_slice(), w, h, [3.0, 2.0, 9.0, 6.0], 0.0, 0.0);
        assert_eq!(v.max.load(Relaxed), 0, "a zero shift samples texel centres exactly");
        assert_eq!(v.texels.load(Relaxed), 8 * 6);
    }
}

/// The POS_CELL (8-pixel) cell of a whole-pixel position: floor(x / 8) without a libm call (x is a floored translation,
/// so the integer conversion is exact; the arithmetic shift floors negative positions too).
#[inline(always)]
fn cell(x: f32) -> i32 {
    (x as i32) >> 3
}
