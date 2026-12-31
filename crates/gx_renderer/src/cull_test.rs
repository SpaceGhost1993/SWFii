//! Mission 26, PC test only, compiled out of the Wii build: reads test settings from M26_ environment variables and
//! records what the culling decided, so tools can check it independently of the code that decided.
//!   M26_NO_CULL        no culling at all: must behave as M25
//!   M26_CULL_PAD=n     margin in lines instead of AA_CULL_PAD (a mutation: too small must fail the tests)
//!   M26_CULL_MASKS     also skip mask-writing draws (a comparison)
//!   M26_TRACE=file     one line per draw per pass, from frame M26_TRACE_FROM for three frames
//!   M26_AUDIT          draw each skipped draw in count-only mode and count samples inside the pass (must stay 0)
//!   M26_PROBE          how much finer culling could save, per triangle and per chunk of triangles
use crate::device::{self, DrawParams, GxVertex, Verts};
use std::io::Write;

pub struct CullTest {
    pub cull: bool,
    pub cull_masks: bool,
    pub pad: f64,
    trace: Option<std::io::BufWriter<std::fs::File>>,
    trace_from: u64,
    audit: bool,
    probe: bool,
    pub audit_skipped: u64,
    pub audit_hits: u64,
    /// Per pass: triangles in draws, and those outside by triangle, by chunks of 32 and 256, and whole draw.
    pub probe_tris: [[u64; 5]; 2],
    pub clone_ns: u64,
    pub pass_ns: [u64; 2],
    /// Per pass: bitmap, shape, rect or line, mask operation, blend group.
    pub commands: [[u64; 5]; 2],
    /// Per pass, of the draws sent on: state setups, with a texture bound, writing a mask, reading a mask, indices or direct vertices.
    pub sent: [[u64; 5]; 2],
}

fn resolved<'a>(v: Verts<'a>, out: &'a mut Vec<GxVertex>) -> (&'a [GxVertex], Vec<usize>) {
    match v {
        Verts::Indexed { buf, count, idx, uni: None } => {
            let all = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const GxVertex, count) };
            out.clear();
            (all, idx.iter().map(|&i| i as usize).collect())
        }
        Verts::Indexed { buf, count, idx, uni } => {
            // Mission 144 (F2): compact layout expanded into `out` (directly indexed)
            out.clear();
            out.extend((0..count).map(|i| crate::device::indexed_vertex(buf, count, uni, i)));
            let ix = idx.iter().map(|&i| i as usize).collect();
            (&out[..], ix)
        }
        Verts::Direct(d) => (d, (0..d.len()).collect()),
    }
}

impl CullTest {
    pub fn from_env() -> Self {
        let on = |n: &str| std::env::var_os(n).is_some();
        Self {
            cull: !on("M26_NO_CULL"),
            cull_masks: on("M26_CULL_MASKS"),
            pad: std::env::var("M26_CULL_PAD").ok().and_then(|v| v.parse().ok()).unwrap_or(device::AA_CULL_PAD),
            trace: std::env::var("M26_TRACE").ok().and_then(|p| std::fs::File::create(p).ok()).map(std::io::BufWriter::new),
            trace_from: std::env::var("M26_TRACE_FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            audit: on("M26_AUDIT"),
            probe: on("M26_PROBE"),
            audit_skipped: 0,
            audit_hits: 0,
            probe_tris: [[0; 5]; 2],
            clone_ns: 0,
            pass_ns: [0; 2],
            commands: [[0; 5]; 2],
            sent: [[0; 5]; 2],
        }
    }

    pub fn observe(&mut self, frame: u64, pass: usize, p: &DrawParams, v: Verts<'_>, skip: bool, audit: impl FnOnce(&DrawParams, Verts<'_>) -> u64) {
        if !skip {
            let s = &mut self.sent[pass];
            s[0] += 1;
            s[1] += !p.tex.is_null() as u64;
            s[2] += (p.zmode == device::zmode::WRITE) as u64;
            s[3] += (p.zmode == device::zmode::TEST_EQUAL) as u64;
            s[4] += match v { Verts::Indexed { idx, .. } => idx.len(), Verts::Direct(d) => d.len() } as u64;
        }
        if self.trace.is_some() && frame >= self.trace_from && frame < self.trace_from + 3 {
            self.write_trace(frame, pass, p, v, skip);
        }
        if self.audit && skip {
            self.audit_skipped += 1;
            let hits = audit(p, v);
            self.audit_hits += hits;
            if hits > 0 {
                println!("AUDIT FAIL frame {frame} pass {pass}: skipped draw touches {hits} samples inside its pass, m {:?} prim {}", p.m, p.prim);
            }
        }
        if self.probe && p.prim == device::prim::TRIANGLES {
            self.measure(pass, p, v);
        }
    }

    /// The exact y range of the vertices the indices use, computed separately from the culling's box.
    fn write_trace(&mut self, frame: u64, pass: usize, p: &DrawParams, v: Verts<'_>, skip: bool) {
        let mut scratch = Vec::new();
        let (verts, idx) = resolved(v, &mut scratch);
        let (mut y0, mut y1, mut hash) = (f64::INFINITY, f64::NEG_INFINITY, 0xcbf29ce484222325u64);
        let (mut x0, mut x1) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut mix = |bits: u64| { hash = (hash ^ bits).wrapping_mul(0x100000001b3); };
        for &i in &idx {
            let q = verts[i];
            let y = p.m[1] as f64 * q.x as f64 + p.m[3] as f64 * q.y as f64 + p.m[5] as f64;
            y0 = y0.min(y);
            y1 = y1.max(y);
            let x = p.m[0] as f64 * q.x as f64 + p.m[2] as f64 * q.y as f64 + p.m[4] as f64;
            x0 = x0.min(x);
            x1 = x1.max(x);
            mix(q.x.to_bits() as u64);
            mix(q.y.to_bits() as u64);
            mix(u32::from_le_bytes(q.rgba) as u64);
        }
        let Some(out) = self.trace.as_mut() else { return };
        let _ = writeln!(out, "{frame} {pass} {} {} {} {} {} {} {} {} {} {} {} {} {:?} {:?} {:?} {:?} {} {x0} {x1} {y0} {y1} {hash:016x}",
            skip as u8, p.zmode, p.zlevel, p.blend, p.color_write, p.prim, p.tex_w, p.tex_h, p.wrap_s, p.wrap_t, p.linear, p._pad,
            p.m, p.mul, p.add, p.tm, idx.len());
        let _ = out.flush();
    }

    fn measure(&mut self, pass: usize, p: &DrawParams, v: Verts<'_>) {
        let mut scratch = Vec::new();
        let (verts, idx) = resolved(v, &mut scratch);
        let rows = device::AA_PASS_ROWS[pass];
        let y = |i: usize| p.m[1] as f64 * verts[i].x as f64 + p.m[3] as f64 * verts[i].y as f64 + p.m[5] as f64;
        let tri_range: Vec<(f64, f64)> = idx.chunks_exact(3).map(|t| {
            let (a, b, c) = (y(t[0]), y(t[1]), y(t[2]));
            (a.min(b).min(c), a.max(b).max(c))
        }).collect();
        let out = |r: (f64, f64)| device::outside_rows(r.0, r.1, rows, self.pad);
        let t = &mut self.probe_tris[pass];
        t[0] += tri_range.len() as u64;
        t[1] += tri_range.iter().filter(|r| out(**r)).count() as u64;
        for (slot, size) in [(2, 32), (3, 256), (4, usize::MAX / 8)] {
            for chunk in tri_range.chunks(size) {
                let r = chunk.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)));
                if out(r) {
                    t[slot] += chunk.len() as u64;
                }
            }
        }
    }

    pub fn report(&self) -> String {
        format!("cull test: audit skipped {} hits {}; probe pass 1 {:?} pass 2 {:?}; clone_us {}; pass_us {:?}; commands {:?}; sent {:?}", self.audit_skipped, self.audit_hits, self.probe_tris[0], self.probe_tris[1],
            self.clone_ns / 1000, [self.pass_ns[0] / 1000, self.pass_ns[1] / 1000], self.commands, self.sent)
    }
}
