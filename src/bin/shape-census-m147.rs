//! Mission 147 (A1, PC tool, never on the Wii): shape census of a SWF. For every DefineShape: Ruffle's ShapeConverter
//! paths (the same code as the Wii), the largest single path's DrawCommand count (the Wii FATAL in beta 1.46 was the
//! exact-size Vec<DrawCommand> of one fill path: 596,428 B = 21,301 x 28 B), and for the largest shapes the heap peak
//! and every allocation >= 256 KiB while Ruffle's tessellator (Wii switches: M58/M62/M114/M142 on) builds the mesh.
//! usage: shape-census-m147 <file.swf> [top N] [tessellate K]
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use wiiflash_memory_player as wmp;

static LOG_N: AtomicUsize = AtomicUsize::new(0);
static LOG: [[AtomicUsize; 3]; 64] = [const { [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)] }; 64];

fn hook(kind: usize, size: usize, _align: usize, cur: usize, _cat: usize) {
    let i = LOG_N.fetch_add(1, Relaxed);
    if i < 64 {
        LOG[i][0].store(kind, Relaxed);
        LOG[i][1].store(size, Relaxed);
        LOG[i][2].store(cur, Relaxed);
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let path = a.get(1).expect("usage: shape-census-m147 <file.swf> [top N] [tessellate K]");
    let top: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let tess: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(5);
    if a.get(2).map(|s| s.as_str()) == Some("compare") {
        return compare(path);
    }
    let data = std::fs::read(path).expect("read");
    let buf = swf::decompress_swf(&data[..]).expect("decompress");
    let parsed = swf::parse_swf(&buf).expect("parse");
    println!("{}: SWF v{} {}x{} px {} fps, {} tags", path, parsed.header.version(),
        parsed.header.stage_size().x_max.to_pixels(), parsed.header.stage_size().y_max.to_pixels(),
        parsed.header.frame_rate().to_f32(), parsed.tags.len());
    let mut shapes: Vec<&swf::Shape> = Vec::new();
    for t in &parsed.tags {
        if let swf::Tag::DefineShape(s) = t {
            shapes.push(s);
        }
    }
    // (id, records, paths, total commands, largest path commands, largest path is fill)
    let mut rows = Vec::new();
    for s in &shapes {
        let d = ruffle_render::shape_utils::DistilledShape::from(*s);
        let (mut total, mut big, mut big_fill, mut contour) = (0usize, 0usize, false, 0usize);
        for p in &d.paths {
            // Mission 147 (A3): longest contour (points between MoveTos: LineTo 1, quadratic 2, cubic 3) = the converter's
            // largest PathSegment (12 B per point on the Wii)
            let cmds = match p {
                ruffle_render::shape_utils::DrawPath::Fill { commands, .. } | ruffle_render::shape_utils::DrawPath::Stroke { commands, .. } => commands,
            };
            let mut run = 0usize;
            for c in cmds.iter() {
                use ruffle_render::shape_utils::DrawCommand as C;
                match c {
                    C::MoveTo(_) => { contour = contour.max(run); run = 1; }
                    C::LineTo(_) => run += 1,
                    C::QuadraticCurveTo { .. } => run += 2,
                    C::CubicCurveTo { .. } => run += 3,
                }
            }
            contour = contour.max(run);
            let (n, f) = match p {
                ruffle_render::shape_utils::DrawPath::Fill { commands, .. } => (commands.len(), true),
                ruffle_render::shape_utils::DrawPath::Stroke { commands, .. } => (commands.len(), false),
            };
            total += n;
            if n > big {
                big = n;
                big_fill = f;
            }
        }
        rows.push((s.id, s.shape.len(), d.paths.len(), total, big, big_fill, s.shape_bounds.clone(), contour));
    }
    rows.sort_by(|x, y| y.4.cmp(&x.4));
    let cmd = std::mem::size_of::<ruffle_render::shape_utils::DrawCommand>();
    println!("{} shapes; DrawCommand = {} B. Largest single paths:", shapes.len(), cmd);
    println!("{:>6} {:>8} {:>6} {:>9} {:>9} {:>10} {:>5} {:>8}  bounds px", "id", "records", "paths", "commands", "max path", "max bytes", "fill", "contour");
    for r in rows.iter().take(top) {
        println!("{:>6} {:>8} {:>6} {:>9} {:>9} {:>10} {:>5} {:>8}  {:.0}x{:.0}", r.0, r.1, r.2, r.3, r.4, r.4 * cmd, r.5, r.7,
            (r.6.x_max - r.6.x_min).to_pixels(), (r.6.y_max - r.6.y_min).to_pixels());
    }
    let over = |lim: usize| rows.iter().filter(|r| r.4 * cmd > lim).count();
    println!("paths needing one block > 64 KiB: {} shapes, > 256 KiB: {}, > 512 KiB: {}", over(64 << 10), over(256 << 10), over(512 << 10));
    let cmax = rows.iter().map(|r| r.7).max().unwrap_or(0);
    println!("longest contour: {} points ({} B as converter points of 12 B); contours > 5,461 points (64 KiB): {} shapes",
        cmax, cmax * 12, rows.iter().filter(|r| r.7 * 12 > 64 << 10).count());
    wmp::m45::M52_HOOK.store(hook as usize, Relaxed);
    for r in rows.iter().take(tess) {
        let s = shapes.iter().find(|s| s.id == r.0).unwrap();
        let base = wmp::heap_current();
        wmp::reset_heap_peak();
        LOG_N.store(0, Relaxed);
        let t0 = std::time::Instant::now();
        let d = ruffle_render::shape_utils::DistilledShape::from(*s);
        let after_distill = wmp::heap_current() - base;
        let mut t = ruffle_render::tessellator::ShapeTessellator::new();
        let mesh = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
        let (left, bytes, largest) = t.wiiflash_m139_take();
        let peak = wmp::heap_peak() - base;
        let (mut v, mut ix) = (0usize, 0usize);
        for dr in &mesh.draws {
            v += dr.vertices.len();
            ix += dr.indices.len();
        }
        println!("shape {}: distilled {} KiB, tessellation peak {} KiB above start, mesh {} draws {} vertices {} indices, \
            {:.1} ms; paths left out {} ({} B, largest {})", r.0, after_distill >> 10, peak >> 10, mesh.draws.len(), v, ix,
            t0.elapsed().as_secs_f64() * 1e3, left, bytes, largest);
        let n = LOG_N.load(Relaxed).min(64);
        for e in LOG.iter().take(n) {
            let k = e[0].load(Relaxed);
            println!("    {} {} B (heap {} KiB)", ["?", "alloc", "zeroed", "realloc", "free"][k.min(4)], e[1].load(Relaxed), e[2].load(Relaxed) >> 10);
        }
        drop(mesh);
        drop(t);
    }
    wmp::m45::M52_HOOK.store(0, Relaxed);
}

/// Mission 147 (A3) exactness check: every DefineShape of the SWF converted and tessellated with M147 off (M62 command
/// lists, lyon Path) and on (segments, path events made on the fly, split pieces). Compared: each path's lyon events, and
/// the meshes as triangle sequences (each triangle's three vertices by value, with its draw kind), plus the triangles that
/// masks draw. Pieces may split a draw and duplicate vertices at the boundary; the triangles must be identical.
fn compare(path: &str) {
    use ruffle_render::shape_utils::{DistilledShape, DrawPath, WIIFLASH_M147_SHAPE};
    use ruffle_render::tessellator::{Mesh, ShapeTessellator};
    let data = std::fs::read(path).expect("read");
    let buf = swf::decompress_swf(&data[..]).expect("decompress");
    let parsed = swf::parse_swf(&buf).expect("parse");
    let shapes: Vec<&swf::Shape> = parsed.tags.iter().filter_map(|t| if let swf::Tag::DefineShape(s) = t { Some(&**s) } else { None }).collect();
    fn soup(m: &Mesh) -> (Vec<(u8, [u32; 9])>, Vec<[u32; 6]>, usize) {
        let mut all = Vec::new();
        let mut mask = Vec::new();
        for d in &m.draws {
            let k = match d.draw_type { ruffle_render::tessellator::DrawType::Color => 0u8, ruffle_render::tessellator::DrawType::Gradient { gradient, .. } => 1 + (gradient as u8) * 4, ruffle_render::tessellator::DrawType::Bitmap(ref b) => 2 + (b.bitmap_id as u8) * 4 };
            for (n, t) in d.indices.chunks(3).enumerate() {
                let v = |i: u32| { let x = &d.vertices[i as usize]; [x.x.to_bits(), x.y.to_bits(), u32::from_le_bytes([x.color.r, x.color.g, x.color.b, x.color.a])] };
                let (a, b, c) = (v(t[0]), v(t[1]), v(t[2]));
                all.push((k, [a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]]));
                if n * 3 < d.mask_index_count as usize {
                    mask.push([a[0], a[1], b[0], b[1], c[0], c[1]]);
                }
            }
        }
        (all, mask, m.draws.len())
    }
    // Mission 147 (A3c): raw DefineShape tag bodies, for the conversion straight from the tag
    let mut raw: std::collections::HashMap<u16, (&[u8], u8)> = std::collections::HashMap::new();
    {
        let mut r = swf::read::Reader::new(&buf.data[..], buf.header.version());
        while let Ok((code, len)) = r.read_tag_code_and_length() {
            let rest: &[u8] = *r.get_mut();
            if len > rest.len() { break; }
            let body = &rest[..len];
            *r.get_mut() = &rest[len..];
            let ver = match code { 2 => 1, 22 => 2, 32 => 3, 83 => 4, 0 => break, _ => continue };
            if body.len() >= 2 { raw.insert(u16::from_le_bytes([body[0], body[1]]), (body, ver)); }
        }
    }
    let (mut st_same, mut st_differ, mut st_missing) = (0usize, 0usize, 0usize);
    let mut t_stream = 0f64;
    let (mut same, mut differ, mut ev_bad, mut paths) = (0usize, 0usize, 0usize, 0usize);
    let (mut t_off, mut t_on) = (0f64, 0f64);
    let (mut draws_off, mut draws_on) = (0usize, 0usize);
    let mut largest_off = 0usize;
    let mut largest_on = 0usize;
    for s in &shapes {
        WIIFLASH_M147_SHAPE.store(true, Relaxed);
        let d = DistilledShape::from(*s);
        for p in &d.paths {
            paths += 1;
            let ok = match p {
                DrawPath::Fill { commands, .. } => ruffle_render::tessellator::wiiflash_m147_events_match(commands, true),
                DrawPath::Stroke { commands, is_closed, .. } => ruffle_render::tessellator::wiiflash_m147_events_match(commands, *is_closed),
            };
            if !ok {
                ev_bad += 1;
                if ev_bad <= 5 { println!("EVENTS DIFFER: shape {}", s.id); }
            }
            let lb = match p { DrawPath::Fill { commands, .. } | DrawPath::Stroke { commands, .. } => commands.largest_block() };
            largest_on = largest_on.max(lb);
        }
        let t0 = std::time::Instant::now();
        let mut t = ShapeTessellator::new();
        let m_on = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
        t_on += t0.elapsed().as_secs_f64();
        WIIFLASH_M147_SHAPE.store(false, Relaxed);
        let d = DistilledShape::from(*s);
        for p in &d.paths {
            let lb = match p { DrawPath::Fill { commands, .. } | DrawPath::Stroke { commands, .. } => commands.largest_block() };
            largest_off = largest_off.max(lb);
        }
        let t0 = std::time::Instant::now();
        let mut t = ShapeTessellator::new();
        let m_off = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
        t_off += t0.elapsed().as_secs_f64();
        // streamed from the tag (M147 on): must equal the parsed-shape conversion
        WIIFLASH_M147_SHAPE.store(true, Relaxed);
        if let Some(&(body, ver)) = raw.get(&s.id) {
            let t0 = std::time::Instant::now();
            let mut rd = swf::read::Reader::new(body, buf.header.version());
            let (head, cursor) = rd.wiiflash_read_define_shape_head(ver).expect("head");
            let src = ruffle_render::shape_utils::WiiflashShapeSource::new(head, cursor).expect("source");
            let d = DistilledShape::wiiflash_try_from_source(&src).expect("streamed conversion");
            let mut t = ShapeTessellator::new();
            let m_st = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
            t_stream += t0.elapsed().as_secs_f64();
            let (x, y) = (soup(&m_on), soup(&m_st));
            if x.0 == y.0 && x.1 == y.1 && m_on.gradients == m_st.gradients { st_same += 1; } else {
                st_differ += 1;
                if st_differ <= 5 { println!("STREAMED DIFFERS: shape {}", s.id); }
            }
        } else {
            st_missing += 1;
        }
        WIIFLASH_M147_SHAPE.store(false, Relaxed);
        let (a, b) = (soup(&m_off), soup(&m_on));
        draws_off += a.2;
        draws_on += b.2;
        // strip the draw kind of solid colour draws only when M114/M147 split them differently: kinds must still match
        if a.0 == b.0 && a.1 == b.1 && m_off.gradients == m_on.gradients {
            same += 1;
        } else {
            differ += 1;
            if differ <= 10 {
                println!("MESH DIFFERS: shape {} (triangles off {} on {}, mask {} / {}, draws {} / {})", s.id, a.0.len(), b.0.len(), a.1.len(), b.1.len(), a.2, b.2);
            }
        }
    }
    WIIFLASH_M147_SHAPE.store(true, Relaxed);
    println!("{}: {} shapes, {} paths | events differ {} | meshes identical {} differ {} | draws off {} on {} | \
        tessellation off {:.0} ms on {:.0} ms | largest command block off {} B on {} B | {}",
        path, shapes.len(), paths, ev_bad, same, differ, draws_off, draws_on, t_off * 1e3, t_on * 1e3, largest_off, largest_on,
        ruffle_render::tessellator::m147_stats::line());
    println!("  streamed from the tag: identical {} differ {} (no raw tag {}) | parse+convert+tessellate {:.0} ms | {}", st_same, st_differ,
        st_missing, t_stream * 1e3, ruffle_render::shape_utils::m147_convert::line());
}
