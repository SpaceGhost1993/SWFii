//! Mission 152 (B3): BitmapData.draw in small windows (child module of backend.rs).
//!
//! Why (PC MODEL, FPAW2 level 2 -> bonus area -> level 2): the level background is a 720 x 480 bitmap with its own
//! 1.4 MB texture. Drawing into it still needed whole-bitmap CPU planes (rows 1,382,400 B, colours 1,036,800 B, each in
//! ONE block). After a bonus area the heap had 6 MB free but no piece above 0.8 MB, so the draw was refused and dropped:
//! the background stayed black for the rest of the level.
//!
//! Now the commands are executed once per window (at most 252 x 252; 124 or 60 when memory is broken up) and each
//! window goes straight into the bitmap's own texture. The largest temporary block is 190 KB, 11 KB in the worst case.
//! Every pixel depends only on itself (Mission 90), so the result equals the whole render. All memory is obtained
//! before the first pixel is written. A draw that reads its own target is left to the whole-bitmap path (its source
//! must keep the old pixels). Switch m152-bands-off.txt (PC WIIFLASH_M152_BANDS_OFF).
use super::*;
use crate::soft::m152::Chunks;
use std::sync::atomic::{AtomicBool, AtomicU32};

pub static BANDS_ON: AtomicBool = AtomicBool::new(true);
/// [draws done in windows, of these: after the older path was refused or could not be used, windows executed, windows
/// smaller than 252, reads its own target (older path), refused, cell draws split into smaller windows] (wrapping)
pub static BANDS_N: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];

pub fn line() -> String {
    let n = |i: usize| BANDS_N[i].load(Rlx);
    format!("windowed bitmap draws {} (done {}, instead of a refused or unusable path {}, windows {}, small windows {}, own-target reads {}, refused {}, tile cells split {}) | shapes completed for draws {} (rebuilds {}, completed {}, used incomplete {}, gradient fills left out {}; broad room passes {}, tiles {} KiB, geometry {} KiB)",
        BANDS_ON.load(Rlx) as u8, n(0), n(1), n(2), n(3), n(4), n(5), n(6),
        ruffle_render::backend::WIIFLASH_M152_SHAPES.load(Rlx) as u8, M152_SHAPES_N[0].load(Rlx), M152_SHAPES_N[1].load(Rlx), M152_SHAPES_N[2].load(Rlx), M152_SHAPES_N[3].load(Rlx),
        M152_ROOM[0].load(Rlx), M152_ROOM[1].load(Rlx), M152_ROOM[2].load(Rlx))
}

/// Draws larger than this go in windows at once (no large planes at all); smaller ones only when M90 could not run.
const DIRECT_PIXELS: u64 = 128 * 1024;

/// Where a window's pixels come from and go to.
pub(super) enum Px<'a> {
    /// a bitmap's single full-size texture
    Tex(&'a GxBitmap),
    /// the texture of tile k of a tiled bitmap, whose cell is `c`
    Tile(&'a GxBitmap, usize, [u32; 4]),
    /// a decoded cell `c` in the scratch; Some(colour) = uniform and not yet written into the scratch
    Cell(&'a mut Vec<u8>, [u32; 4], Option<[u8; 4]>),
}

pub(super) enum End {
    /// something may have been drawn (true) or certainly nothing (false)
    Done(bool),
    Refused,
    ReadsItself,
}

impl Px<'_> {
    fn load(&self, w: [u32; 4], rgb: &mut Vec<[u8; 3]>, alpha: &mut Vec<u8>) {
        rgb.clear();
        alpha.clear();
        let n = (w[2] * w[3]) as usize;
        match self {
            Px::Cell(_, _, Some(u)) => {
                rgb.resize(n, [u[0], u[1], u[2]]);
                alpha.resize(n, u[3]);
            }
            Px::Cell(b, c, None) => load_tiled(b, c[2], [w[0] - c[0], w[1] - c[1], w[2], w[3]], rgb, alpha),
            Px::Tex(g) => {
                let t = g.tex.borrow();
                load_tiled(t.buf.0.as_slice(), t.w, w, rgb, alpha)
            }
            Px::Tile(g, k, c) => {
                let b = g.m94.m140.borrow();
                let t = b.as_ref().and_then(|tl| tl.tiles[*k].as_ref()).expect("m140 tile");
                load_tiled(t.buf.0.as_slice(), t.w, [w[0] - c[0], w[1] - c[1], w[2], w[3]], rgb, alpha)
            }
        }
    }
    fn store(&mut self, d: &SoftDevice) {
        match self {
            Px::Tex(g) => {
                let mut t = g.tex_mut();
                let (tw, th) = (t.w, t.h);
                d.m152_tile_rows(0, 0, tw, th, t.buf.0.as_mut_slice());
            }
            Px::Tile(g, k, c) => {
                let mut b = g.m94.m140.borrow_mut();
                let t = b.as_mut().and_then(|tl| tl.tiles[*k].as_mut()).expect("m140 tile");
                let (tw, th) = (t.w, t.h);
                d.m152_tile_rows(c[0], c[1], tw, th, t.buf.0.as_mut_slice());
            }
            Px::Cell(b, c, uni) => {
                if let Some(u) = uni.take() {
                    // the whole cell (padding too) in its colour, then the drawn rows; the capacity is there already
                    b.clear();
                    b.resize(texels::tiled_size(c[2], c[3]), 0);
                    for bl in b.chunks_exact_mut(64) {
                        crate::m142tile::block_fill(bl.try_into().unwrap(), [u[3], u[0], u[1], u[2]]);
                    }
                }
                d.m152_tile_rows(c[0], c[1], c[2], c[3], b);
            }
        }
    }
}

/// The rectangle r of a tiled RGBA8 texture (width w) as colour and alpha planes; the capacity is reserved.
fn load_tiled(data: &[u8], w: u32, r: [u32; 4], rgb: &mut Vec<[u8; 3]>, alpha: &mut Vec<u8>) {
    let row_bytes = (w.next_multiple_of(4) / 4 * 64) as usize;
    for y in r[1]..r[1] + r[3] {
        let line = &data[y as usize / 4 * row_bytes..(y as usize / 4 + 1) * row_bytes];
        let sub = y as usize % 4 * 8;
        let (mut x, end) = (r[0] as usize, (r[0] + r[2]) as usize);
        while x < end {
            let i = x / 4 * 64 + sub;
            if x % 4 == 0 && x + 4 <= end {
                // four texels of one block
                let b: &[u8; 40] = line[i..i + 40].try_into().unwrap();
                rgb.extend_from_slice(&[[b[1], b[32], b[33]], [b[3], b[34], b[35]], [b[5], b[36], b[37]], [b[7], b[38], b[39]]]);
                alpha.extend_from_slice(&[b[0], b[2], b[4], b[6]]);
                x += 4;
                continue;
            }
            let i = i + x % 4 * 2;
            rgb.push([line[i + 1], line[i + 32], line[i + 33]]);
            alpha.push(line[i]);
            x += 1;
        }
    }
}

/// Mission 153 (C1): every window draws the same commands and added their shapes and bitmaps to the frame's keep lists again
/// (FPAW2: 32,768 entries in one block). One reference to each is enough: the list is made unique once it has more than `limit`
/// entries; `limit` follows the number of unique ones. Over the whole frame: a tiled picture is thousands of windowed draws.
fn keep_once<T>(v: &mut Vec<T>, limit: &mut usize, key: impl Fn(&T) -> usize) {
    if v.len() < 256 {
        *limit = 256; // a new frame
    }
    if v.len() <= *limit {
        return;
    }
    v.sort_unstable_by_key(&key);
    let mut w = 0;
    for i in 0..v.len() {
        if w == 0 || key(&v[i]) != key(&v[w - 1]) {
            v.swap(w, i);
            w += 1;
        }
    }
    v.truncate(w);
    *limit = 2 * w + 256;
}

impl<D: GxDevice + 'static> GxRenderBackend<D> {
    /// Executes `commands` over the rectangle `area` of a w x h image, window by window. Every plane is reserved before
    /// the first window. `own` = address range of the target's texture (a draw from it ends the run before any write).
    pub(super) fn m152_windows(&mut self, commands: &CommandList, size: [u32; 2], area: [u32; 4], chunks: &mut Option<Box<Chunks>>, own: (usize, usize), px: &mut Px<'_>) -> End {
        let depth = m142_uses_depth(commands);
        let mut side = 0;
        for s in [252u32, 124, 60] {
            #[cfg(test)]
            if s > tests::MAX_SIDE.load(Rlx) {
                continue;
            }
            let n = (area[2].min(s) * area[3].min(s)) as usize;
            let sc = &mut self.scratch;
            if crate::soft::m138_try_reserve(&mut sc.rgb, n) && crate::soft::m138_try_reserve(&mut sc.alpha, n)
                && (!depth || crate::soft::m138_try_reserve(&mut sc.z, n))
            {
                side = s;
                break;
            }
        }
        if side == 0 {
            BANDS_N[5].fetch_add(1, Rlx);
            return End::Refused;
        }
        self.scratch.last_used_frame = self.stats.frames;
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        let (mut touched, mut n, mut reads) = (false, 0u32, false);
        'all: for y in (area[1]..area[1] + area[3]).step_by(side as usize) {
            for x in (area[0]..area[0] + area[2]).step_by(side as usize) {
                let win = [x, y, side.min(area[0] + area[2] - x), side.min(area[1] + area[3] - y)];
                let sc = &mut self.scratch;
                let (mut rgb, mut alpha, z) = (std::mem::take(&mut sc.rgb), std::mem::take(&mut sc.alpha), std::mem::take(&mut sc.z));
                let t = std::time::Instant::now();
                px.load(win, &mut rgb, &mut alpha);
                m150_stream_t(1, t); // stream line: setup = the window's pixels in, execute, read back = pixels out
                let t = std::time::Instant::now();
                let mut dev = SoftDevice::m152_window(size[0], size[1], win, rgb, alpha, z, own);
                if let Some(mut c) = chunks.take() {
                    c.restart();
                    dev.m152_set_chunks(c);
                }
                self.mask_state = MaskState::NoMask;
                self.num_masks = 0;
                self.blend_stack.clear();
                self.offscreen = Some(dev);
                commands.execute_ref(self);
                keep_once(&mut self.keep_shapes, &mut self.m153_keep_limit[0], |s| Arc::as_ptr(&s.0) as *const u8 as usize);
                keep_once(&mut self.keep_bitmaps, &mut self.m153_keep_limit[1], |s| Arc::as_ptr(&s.0) as *const u8 as usize);
                let mut dev = self.offscreen.take().expect("offscreen target");
                *chunks = dev.m152_take_chunks();
                m150_stream_t(2, t);
                let t = std::time::Instant::now();
                n += 1;
                reads = dev.m152_own.1 == usize::MAX;
                let drawn = dev.m152_rows[0] < dev.m152_rows[1];
                if drawn && !reads {
                    px.store(&dev);
                    touched = true;
                }
                m150_stream_t(3, t);
                let (rgb, alpha, z) = dev.m152_into_planes();
                (self.scratch.rgb, self.scratch.alpha, self.scratch.z) = (rgb, alpha, z);
                if reads {
                    break 'all; // seen in the first window (every draw reaches the target), so nothing was written
                }
            }
        }
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        BANDS_N[2].fetch_add(n, Rlx);
        if side < 252 {
            BANDS_N[3].fetch_add(n, Rlx);
        }
        if reads { End::ReadsItself } else { End::Done(touched) }
    }

    /// BitmapData.draw into a bitmap with its own full-size texture, in windows. `after` = the Mission 90 path did not
    /// run. None = nothing changed; the caller goes on with the older paths.
    pub(super) fn m152_band_render(&mut self, handle: &BitmapHandle, commands: &CommandList, bounds: PixelRegion, own: Option<PixelRegion>, after: bool) -> Option<(GxSync, u64)> {
        if !BANDS_ON.load(Rlx) || self.offscreen.is_some() || !M121_DRAW_WINDOW.load(Rlx) {
            return None;
        }
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        let g = as_gx_bitmap(handle)?;
        let (w, h) = (g.width, g.height);
        let own_tex = {
            let t = g.tex.borrow();
            if t.w != w || t.h != h || t.buf.0.is_stand_in() {
                return None;
            }
            let s = t.buf.0.as_slice();
            (s.as_ptr() as usize, s.as_ptr() as usize + s.len())
        };
        // the lazy read-back reads the texture: the same conditions as Mission 121
        if own.is_none() || g.backing.borrow().is_some() || g.m94.src.borrow().is_some() || g.m94.rows.borrow().is_some()
            || (w as u64) * (h as u64) > OFFSCREEN_MAX_PIXELS
        {
            return None;
        }
        let mut u = bounds;
        u.clamp(w, h);
        let mut o = own?;
        o.clamp(w, h);
        if o.width() == 0 || o.height() == 0 || (!after && (o.width() as u64) * (o.height() as u64) <= DIRECT_PIXELS) {
            return None;
        }
        // The whole bitmap, window by window: a draw that reaches past its announced region is complete too (Mission
        // 90 needed a second, whole render for it); windows nothing touches cost only their rejected triangles.
        let mut chunks = crate::soft::m152::CULL_ON.load(Rlx).then(|| Box::new(Chunks::default()));
        match self.m152_windows(commands, [w, h], [0, 0, w, h], &mut chunks, own_tex, &mut Px::Tex(g)) {
            End::Refused => return None,
            End::ReadsItself => {
                BANDS_N[4].fetch_add(1, Rlx);
                return None;
            }
            End::Done(touched) => {
                if touched {
                    self.dev.flush(&g.tex.borrow().buf.0);
                }
            }
        }
        BANDS_N[0].fetch_add(1, Rlx);
        if after {
            BANDS_N[1].fetch_add(1, Rlx);
        }
        Some((GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), u)), m139_scaled: false, m140_tiled: false }, (w * h) as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::super::m97_tests::Rng;
    use super::*;
    use ruffle_render::commands::RenderBlendMode;
    /// Largest window the tests allow (60 = as in a broken-up heap).
    pub(super) static MAX_SIDE: AtomicU32 = AtomicU32::new(252);
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn at(a: f32, b: f32, c: f32, d: f32, x: f64, y: f64) -> Matrix {
        Matrix { a, b, c, d, tx: Twips::from_pixels(x), ty: Twips::from_pixels(y) }
    }
    fn full(w: u32, h: u32) -> PixelRegion {
        PixelRegion { x_min: 0, y_min: 0, x_max: w, y_max: h }
    }

    /// Rectangles (rotated, transparent, partly outside), a scaled and smoothed bitmap, a mask and a blend layer.
    fn commands(rng: &mut Rng, w: u32, h: u32, src: &BitmapHandle, sw: u32, sh: u32) -> CommandList {
        let mut c = CommandList::new();
        let r = |rng: &mut Rng, n: u32| (rng.next() % n) as f64;
        let col = |rng: &mut Rng| Color { r: rng.next() as u8, g: rng.next() as u8, b: rng.next() as u8, a: if rng.next() % 2 == 0 { 255 } else { rng.next() as u8 } };
        for _ in 0..6 {
            let (x, y) = (r(rng, w) - 60.0, r(rng, h) - 60.0);
            let m = at(r(rng, w) as f32 * 0.6, r(rng, 90) as f32 - 45.0, r(rng, 90) as f32 - 45.0, r(rng, h) as f32 * 0.6, x, y);
            c.draw_rect(col(rng), m);
        }
        let t = Transform { matrix: at(2.3, 0.2, -0.3, 1.9, r(rng, w / 2), r(rng, h / 2)), ..Default::default() };
        c.render_bitmap(src.clone(), t, rng.next() % 2 == 0, PixelSnapping::Never, full(sw, sh));
        c.push_mask();
        c.draw_rect(Color { r: 0, g: 0, b: 0, a: 255 }, at(w as f32 * 0.5, 30.0, -40.0, h as f32 * 0.5, 150.0, 90.0));
        c.activate_mask();
        c.draw_rect(col(rng), at(w as f32, 0.0, 0.0, h as f32, 0.0, 0.0));
        c.deactivate_mask();
        c.draw_rect(Color { r: 0, g: 0, b: 0, a: 255 }, at(w as f32 * 0.5, 30.0, -40.0, h as f32 * 0.5, 150.0, 90.0));
        c.pop_mask();
        let mut l = CommandList::new();
        l.draw_rect(col(rng), at(w as f32 * 0.7, 0.0, 0.0, h as f32 * 0.4, 40.0, 200.0));
        c.blend(l, RenderBlendMode::Builtin(swf::BlendMode::Add));
        c
    }

    fn draw(r: &mut GxRenderBackend<SoftDevice>, h: &BitmapHandle, c: CommandList, region: PixelRegion, on: bool) -> (Vec<u8>, Vec<u8>, [u32; 2]) {
        BANDS_ON.store(on, Rlx);
        let n = [BANDS_N[0].load(Rlx), BANDS_N[4].load(Rlx)];
        r.m121_own = Some(region);
        let sync = r.render_offscreen(h.clone(), c, StageQuality::High, region).expect("drawn");
        let mut px = Vec::new();
        r.resolve_sync_handle(sync, Box::new(|d, stride| {
            let row = region.width() as usize * 4;
            for y in 0..region.height() as usize { px.extend_from_slice(&d[y * stride as usize..][..row]); }
        })).unwrap();
        BANDS_ON.store(true, Rlx);
        let tex = as_gx_bitmap(h).unwrap().tex.borrow().buf.0.as_slice().to_vec();
        (tex, px, [BANDS_N[0].load(Rlx) - n[0], BANDS_N[4].load(Rlx) - n[1]])
    }

    #[test]
    fn m153_keep_once_keeps_one_of_each() {
        let (mut v, mut lim) = (Vec::new(), 0);
        for i in 0..100_000usize {
            v.push(i * 7919 % 300);
            keep_once(&mut v, &mut lim, |x| *x);
            assert!(v.len() <= 2 * 300 + 256);
        }
        v.sort_unstable();
        v.dedup();
        assert_eq!(v, (0..300).collect::<Vec<_>>());
    }

    #[test]
    fn m152_windowed_draw_equals_the_whole_bitmap_draw() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut rng = Rng(0x152_0b3);
        for (case, (w, h)) in [(720u32, 480u32), (701, 479), (640, 333), (512, 1000), (720, 480), (701, 479)].into_iter().enumerate() {
            MAX_SIDE.store([252, 60, 124][case % 3], Rlx);
            let mut r = GxRenderBackend::new(SoftDevice::new(1, 1));
            let img = |rng: &mut Rng, w: u32, h: u32| {
                let px: Vec<u8> = (0..w * h).flat_map(|_| { let v = rng.next(); let a = if v & 0x300 == 0 { v as u8 } else { 255 }; [(v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8].into_iter().map(move |c| (c as u32 * a as u32 / 255) as u8).chain([a]) }).collect();
                Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, px)
            };
            let start = img(&mut rng, w, h);
            let a = r.register_bitmap(start.clone()).unwrap();
            let b = r.register_bitmap(start).unwrap();
            let src = img(&mut rng, 130, 77);
            let src = r.register_bitmap(src).unwrap();
            for step in 0..3 {
                let c = commands(&mut rng, w, h, &src, 130, 77);
                let (ta, pa, na) = draw(&mut r, &a, c.clone(), full(w, h), true);
                let (tb, pb, nb) = draw(&mut r, &b, c, full(w, h), false);
                assert_eq!((na, nb), ([1, 0], [0, 0]), "case {case} step {step}: path taken");
                assert!(ta == tb, "case {case} step {step}: texture differs");
                assert!(pa == pb, "case {case} step {step}: read back differs");
            }
        }
        MAX_SIDE.store(252, Rlx);
    }

    /// A bitmap drawn into itself: its old pixels are the source, so the windows step aside before writing anything.
    #[test]
    fn m152_a_draw_that_reads_its_target_keeps_the_whole_bitmap_path() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut rng = Rng(0x152_5e1f);
        let (w, h) = (720u32, 480u32);
        let mut r = GxRenderBackend::new(SoftDevice::new(1, 1));
        let px: Vec<u8> = (0..w * h).flat_map(|_| { let v = rng.next(); [v as u8, (v >> 8) as u8, (v >> 16) as u8, 255] }).collect();
        let start = Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, px);
        let a = r.register_bitmap(start.clone()).unwrap();
        let b = r.register_bitmap(start).unwrap();
        let list = |s: &BitmapHandle| {
            let mut c = CommandList::new();
            // first something harmless far from the source, then the bitmap itself moved by (90, 40)
            c.draw_rect(Color { r: 9, g: 200, b: 30, a: 255 }, at(20.0, 0.0, 0.0, 20.0, 600.0, 400.0));
            c.render_bitmap(s.clone(), Transform { matrix: at(1.0, 0.0, 0.0, 1.0, 90.0, 40.0), ..Default::default() }, false, PixelSnapping::Never, full(w, h));
            c
        };
        let (ta, pa, na) = draw(&mut r, &a, list(&a), full(w, h), true);
        let (tb, pb, nb) = draw(&mut r, &b, list(&b), full(w, h), false);
        assert_eq!((na, nb), ([0, 1], [0, 0]));
        assert!(ta == tb && pa == pb);
    }
}
