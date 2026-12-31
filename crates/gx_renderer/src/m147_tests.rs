//! Mission 147 tests (child of `backend`): a shape whose conversion was refused is registered incomplete (never silently
//! complete), its first retries keep the M134 schedule, later ones run only after progress (texture memory freed since
//! the last failure, an obtainable-memory reading that fits, or 512 frames), held retries are counted, an owner's refused
//! rebuild reschedules, and the gate off = M134 schedule. Globals: every test holds the M97 test lock.
use super::*;
use ruffle_render::backend::null::NullBitmapSource;
use std::sync::atomic::Ordering::Relaxed as R;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    super::m97_tests::LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn empty() -> DistilledShape<'static> {
    DistilledShape { paths: vec![], shape_bounds: Default::default(), edge_bounds: Default::default(), id: 9 }
}

/// A static shape registered with a refused conversion (one left-out draw of `need` bytes).
fn refused(b: &mut GxRenderBackend<SoftDevice>, need: usize) -> ShapeHandle {
    for _ in 0..1000 {
        ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_STATIC);
        ruffle_render::tessellator::WIIFLASH_M147_PRE_REFUSED.store(need, R);
        let h = b.register_shape(empty(), &NullBitmapSource);
        let s = (&*h.0 as &dyn Any).downcast_ref::<GxShape>().unwrap();
        if s.m54_class() == Some(0) && s.m134_short.get() == 1 {
            return h;
        }
    }
    panic!("registration never got the static origin");
}

fn gx(h: &ShapeHandle) -> &GxShape {
    (&*h.0 as &dyn Any).downcast_ref::<GxShape>().unwrap()
}

/// Frames until the shape is due (not resident), running the owner's rebuild then (refused again), at most `max` frames.
fn next_retry(b: &mut GxRenderBackend<SoftDevice>, h: &ShapeHandle, max: u64) -> Option<u64> {
    let f0 = b.stats.frames;
    while b.stats.frames < f0 + max {
        b.stats.frames += 1;
        if !b.wiiflash_shape_resident(h) {
            // the owner converts again (refused again in this test) and reports it
            b.wiiflash_shape_build_refused(h, gx(h).m134_need.get() as usize);
            return Some(b.stats.frames - f0);
        }
    }
    None
}

#[test]
fn m147_refused_conversion_registers_incomplete() {
    let _l = lock();
    m134e::ON.store(true, R);
    let mut b = GxRenderBackend::new(SoftDevice::new(16, 16));
    let h = refused(&mut b, 600_000);
    let s = gx(&h);
    assert_eq!(s.m134_short.get(), 1, "refused conversion must leave the shape incomplete");
    assert!(s.m134_need.get() >= 600_000);
    assert_eq!(ruffle_render::tessellator::WIIFLASH_M147_PRE_REFUSED.load(R), 0, "taken by the tessellation");
    // a normal registration afterwards is complete (the flag does not leak)
    ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_STATIC);
    let h2 = b.register_shape(empty(), &NullBitmapSource);
    assert_eq!(gx(&h2).m134_short.get(), 0);
}

#[test]
fn m147_gate_holds_retries_without_progress_and_releases_on_progress() {
    let _l = lock();
    m134e::ON.store(true, R);
    m147g::ON.store(true, R);
    m102s::AVAIL_KIB.store(100, R); // obtainable memory far below the need
    m102s::HEADROOM.store(m102s::DEFAULT_HEADROOM, R);
    let mut b = GxRenderBackend::new(SoftDevice::new(16, 16));
    let h = refused(&mut b, 600_000);
    // first FREE_TRIES retries: the M134 schedule (+1 frame, then doubling)
    let mut gaps = vec![];
    for _ in 0..m147g::FREE_TRIES {
        gaps.push(next_retry(&mut b, &h, 1000).expect("free retry"));
    }
    assert!(gaps.iter().all(|&g| g <= 8), "{gaps:?}");
    // no progress: held; next retry only at the 512-frame limit
    let held0 = m147g::HELD.load(R);
    let g = next_retry(&mut b, &h, 2000).expect("retry at the limit");
    assert!(g >= m147g::MAX_WAIT - m147g::HOLD_RECHECK && g <= m147g::MAX_WAIT + m147g::HOLD_RECHECK, "gap {g}");
    assert!(m147g::HELD.load(R) > held0, "held retries counted");
    // progress: texture memory freed >= need -> the very next check retries
    let f = crate::device::M99_FREED_KIB.load(R);
    crate::device::M99_FREED_KIB.store(f.wrapping_add(700), R);
    let g = next_retry(&mut b, &h, 2000).expect("retry after progress");
    assert!(g <= m147g::HOLD_RECHECK + 64, "gap after progress {g}");
    // obtainable memory that fits -> retried on schedule
    m102s::AVAIL_KIB.store(64 << 10, R);
    let g = next_retry(&mut b, &h, 2000).expect("retry when it fits");
    assert!(g <= 64, "gap when fits {g}");
    m102s::AVAIL_KIB.store(u32::MAX, R);
}

#[test]
fn m147_gate_off_is_m134_schedule() {
    let _l = lock();
    m134e::ON.store(true, R);
    m147g::ON.store(false, R);
    m102s::AVAIL_KIB.store(100, R);
    let mut b = GxRenderBackend::new(SoftDevice::new(16, 16));
    let h = refused(&mut b, 600_000);
    let mut gaps = vec![];
    for _ in 0..9 {
        gaps.push(next_retry(&mut b, &h, 1000).expect("retry"));
    }
    // M134: doubling up to 64 frames, then every 64 frames, progress or not
    assert!(gaps.iter().all(|&g| g <= 64), "{gaps:?}");
    assert_eq!(*gaps.last().unwrap(), 64);
    m147g::ON.store(true, R);
    m102s::AVAIL_KIB.store(u32::MAX, R);
}

/// Mission 152 (B4): inside a BitmapData.draw an incomplete shape is due at once, whatever the retry schedule says, at most
/// M152_TRIES times per draw; a successful rebuild completes it; outside a draw nothing changes.
#[test]
fn m152_incomplete_shape_is_completed_inside_a_draw() {
    use ruffle_render::backend::{WIIFLASH_M152_SHAPES, WiiflashM152Draw};
    let _l = lock();
    m134e::ON.store(true, R);
    m147g::ON.store(true, R);
    m102s::AVAIL_KIB.store(100, R);
    let mut b = GxRenderBackend::new(SoftDevice::new(16, 16));
    let h = refused(&mut b, 600_000);
    assert!(b.wiiflash_shape_resident(&h), "not due in its own frame (M134)");
    // refused again and again: two tries in one draw, then the draw goes on
    {
        let _d = WiiflashM152Draw::new();
        let mut n = 0;
        while !b.wiiflash_shape_resident(&h) {
            b.wiiflash_shape_build_refused(&h, 600_000);
            n += 1;
            assert!(n <= 2, "unbounded");
        }
        assert_eq!(n, 2);
    }
    assert!(b.wiiflash_shape_resident(&h), "outside a draw: M134 schedule");
    WIIFLASH_M152_SHAPES.store(false, R);
    { let _d = WiiflashM152Draw::new(); assert!(b.wiiflash_shape_resident(&h), "switch off"); }
    WIIFLASH_M152_SHAPES.store(true, R);
    // room for a draw: geometry of other shapes goes (however recently drawn), of shapes this draw uses stays
    {
        use swf::{Color, FillStyle};
        let mk = |b: &mut GxRenderBackend<SoftDevice>| loop {
            ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_STATIC);
            let style = FillStyle::Color(Color::WHITE);
            let p = |x: i32, y: i32| swf::Point::new(swf::Twips::from_pixels_i32(x), swf::Twips::from_pixels_i32(y));
            let cmds = vec![ruffle_render::shape_utils::DrawCommand::MoveTo(p(0, 0)), ruffle_render::shape_utils::DrawCommand::LineTo(p(9, 0)),
                ruffle_render::shape_utils::DrawCommand::LineTo(p(9, 9)), ruffle_render::shape_utils::DrawCommand::LineTo(p(0, 0))];
            let mut d = empty();
            d.paths = vec![ruffle_render::shape_utils::DrawPath::Fill { style: &style, commands: cmds.into(), winding_rule: ruffle_render::shape_utils::FillRule::EvenOdd }];
            let h = b.register_shape(d, &NullBitmapSource);
            if gx(&h).m54_class() == Some(0) { return h; }
        };
        let (used, other) = (mk(&mut b), mk(&mut b));
        assert!(!gx(&used).draws.borrow().is_empty());
        let _d = WiiflashM152Draw::new();
        assert!(b.wiiflash_shape_resident(&used));
        b.m152_broad_room(1);
        assert!(!gx(&used).evicted.get() && gx(&other).evicted.get(), "used {} other {}", gx(&used).evicted.get(), gx(&other).evicted.get());
        assert!(!b.wiiflash_shape_resident(&other), "rebuilt at its next use");
    }
    // the next draw tries again; the rebuild succeeds now
    {
        let _d = WiiflashM152Draw::new();
        assert!(!b.wiiflash_shape_resident(&h));
        b.wiiflash_regenerate_shape(&h, empty(), &NullBitmapSource);
        assert_eq!(gx(&h).m134_short.get(), 0, "complete");
        assert!(b.wiiflash_shape_resident(&h));
    }
    m102s::AVAIL_KIB.store(u32::MAX, R);
}

/// Mission 154 (G3): the 4 KiB pieces of a draw's last try hold the same triangles, in the same order, with the same corners,
/// colours, kinds and mask part as the normal cut; no buffer of them is larger than a piece.
#[test]
fn m154_smallest_pieces_hold_the_same_triangles() {
    use ruffle_render::shape_utils::{DrawCommand, DrawPath, FillRule};
    use ruffle_render::tessellator::{DrawType, ShapeTessellator, WiiflashM152Small, WIIFLASH_M154_LAST_BYTES};
    use swf::{Color, FillStyle, Gradient, GradientInterpolation, GradientRecord, GradientSpread, LineStyle, Twips};
    let _l = lock();
    let p = |x: f64, y: f64| swf::Point::new(Twips::from_pixels(x), Twips::from_pixels(y));
    let ring = |cx: f64, cy: f64, r: f64, n: usize| {
        let mut c = Vec::new();
        for i in 0..=n {
            let a = i as f64 * std::f64::consts::TAU / n as f64;
            let q = r * (1.0 + 0.3 * ((i % n) as f64 * 1.7).sin());
            let v = p(cx + q * a.cos(), cy + q * a.sin());
            c.push(if i == 0 { DrawCommand::MoveTo(v) } else { DrawCommand::LineTo(v) });
        }
        c
    };
    let solid: Vec<FillStyle> = (0..7).map(|i| FillStyle::Color(Color { r: i * 30, g: 200 - i * 9, b: 5, a: if i == 3 { 90 } else { 255 } })).collect();
    let grad = FillStyle::LinearGradient(Gradient { matrix: swf::Matrix::IDENTITY, spread: GradientSpread::Pad, interpolation: GradientInterpolation::Rgb,
        records: vec![GradientRecord { ratio: 0, color: Color::WHITE }, GradientRecord { ratio: 255, color: Color::BLACK }] });
    let line = LineStyle::new().with_width(Twips::from_pixels(2.0)).with_color(Color { r: 9, g: 9, b: 200, a: 255 });
    let shape = || {
        let fill = |style, c: Vec<DrawCommand>| DrawPath::Fill { style, commands: c.into(), winding_rule: FillRule::EvenOdd };
        let mut paths = vec![fill(&solid[0], ring(500.0, 500.0, 400.0, 6000)), fill(&grad, ring(300.0, 700.0, 250.0, 3000))];
        paths.extend((0..400).map(|i| fill(&solid[i % 7], ring((i % 20 * 40) as f64, (i / 20 * 40) as f64, 17.0, 9 + i % 13))));
        paths.push(DrawPath::Stroke { style: &line, is_closed: true, commands: ring(400.0, 400.0, 350.0, 2500).into() });
        let mut s = empty();
        s.paths = paths;
        s
    };
    let cut = |last: bool| {
        let _s = if last { WiiflashM152Small::rebuild(true) } else { None };
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape_with_scale(shape(), &NullBitmapSource, 1.0);
        assert_eq!(t.wiiflash_m139_take().0, 0, "nothing refused");
        let mut out = Vec::new();
        let mut most = 0;
        for d in &m.draws {
            most = most.max(d.vertices.len() * std::mem::size_of_val(&d.vertices[0])).max(d.indices.len() * 4);
            let k = match &d.draw_type { DrawType::Color => 0u32, DrawType::Gradient { gradient, .. } => 1 + *gradient as u32, _ => 99 };
            for (i, &x) in d.indices.iter().enumerate() {
                let v = &d.vertices[x as usize];
                out.push((k, (i as u32) < d.mask_index_count, v.x.to_bits(), v.y.to_bits(), [v.color.r, v.color.g, v.color.b, v.color.a]));
            }
        }
        (out, m.draws.len(), most)
    };
    let (a, b) = (cut(false), cut(true));
    println!("corners {} draws {} -> {} largest {} -> {}", a.0.len(), a.1, b.1, a.2, b.2);
    assert!(a.0.len() > 30_000 && b.1 > a.1 * 5, "weak test");
    assert!(b.2 <= WIIFLASH_M154_LAST_BYTES + 1024, "piece of {} bytes", b.2);
    assert!(a.0 == b.0, "different triangles");
}

/// Mission 155.2 (G): a piece list with chunks has the same entries in the same order as a Vec.
#[test]
fn m1552_piece_lists_keep_their_order() {
    use ruffle_render::wiiflash_pieces::Pieces;
    let mut p: Pieces<u32> = Pieces::new();
    for i in 0..100 {
        if i == 37 {
            p.chunk(1).unwrap(); // as if the block could not grow: from here on in chunks
        }
        p.try_reserve(1 + i as usize % 2).unwrap();
        p.push(i);
    }
    assert!(ruffle_render::wiiflash_pieces::STATS[1].load(std::sync::atomic::Ordering::Relaxed) >= 4);
    assert!(p.len() == 100 && !p.is_empty() && p.get(100).is_none());
    assert!(p.iter().copied().eq(0..100) && (&p).into_iter().copied().eq(0..100) && (0..100).all(|i| p.get(i) == Some(&(i as u32))));
    p.iter_mut().for_each(|v| *v += 1);
    assert!(p.into_iter().eq(1..101));
}
