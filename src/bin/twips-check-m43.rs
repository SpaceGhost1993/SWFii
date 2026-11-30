//! WiiFlash Mission 43: exhaustive check of the inline twips rounding against the original (M42) function, plus
//! whole matrix/point/delta/rectangle operations and PC micro-timings.
//! usage: twips-check-m43 [threads] [random_cases]
use ruffle_render::matrix::wiiflash_m43::{mul_delta, mul_matrix, mul_point, mul_rect, round_fast, round_m42};
use ruffle_render::matrix::Matrix;
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;
use swf::{Point, PointDelta, Rectangle, Twips};

fn exhaustive(threads: u64) -> (u64, Vec<u32>) {
    let mism = AtomicU64::new(0);
    let first = std::sync::Mutex::new(Vec::new());
    let chunk = (1u64 << 32) / threads;
    std::thread::scope(|s| {
        for t in 0..threads {
            let (mism, first) = (&mism, &first);
            s.spawn(move || {
                let lo = t * chunk;
                let hi = if t == threads - 1 { 1u64 << 32 } else { lo + chunk };
                let mut local = 0u64;
                for b in lo..hi {
                    let f = f32::from_bits(b as u32);
                    if round_m42(f) != round_fast(f) {
                        local += 1;
                        let mut v = first.lock().unwrap();
                        if v.len() < 16 {
                            v.push(b as u32);
                        }
                    }
                }
                mism.fetch_add(local, Relaxed);
            });
        }
    });
    (mism.load(Relaxed), first.into_inner().unwrap())
}

/// Every k + 0.5 tie and its neighbouring floats for |k| up to 2^24, every power of two and its neighbours, the
/// i32 limits and their neighbours, specials.
fn focused() -> (u64, u64) {
    let mut vals: Vec<f32> = vec![0.0, -0.0, f32::MIN_POSITIVE, -f32::MIN_POSITIVE, f32::from_bits(1), f32::from_bits(0x8000_0001),
        f32::MAX, f32::MIN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, -f32::NAN, f32::from_bits(0x7fc0_0001), f32::from_bits(0xff80_0001),
        f32::EPSILON, 0.49999997, -0.49999997, 0.5, -0.5, 1.5, -1.5, 2.5, -2.5];
    for k in -(1i64 << 24)..=(1i64 << 24) {
        let tie = k as f64 + 0.5;
        let f = tie as f32;
        if f as f64 == tie {
            vals.extend([f, f32::from_bits(f.to_bits().wrapping_add(1)), f32::from_bits(f.to_bits().wrapping_sub(1))]);
        }
        if k % 4096 == 0 {
            vals.push(k as f32);
        }
    }
    for e in 0..128 {
        for s in [1.0f32, -1.0] {
            let p = s * 2f32.powi(e);
            vals.extend([p, f32::from_bits(p.to_bits() + 1), f32::from_bits(p.to_bits() - 1)]);
        }
    }
    for c in [2147483648.0f32, -2147483648.0, 2147483520.0, -2147483520.0, 2147483904.0, -2147483904.0, 8388608.0, -8388608.0, 16777216.0, -16777216.0] {
        vals.extend([c, f32::from_bits(c.to_bits() + 1), f32::from_bits(c.to_bits() - 1)]);
    }
    let mut bad = 0;
    for &f in &vals {
        if round_m42(f) != round_fast(f) {
            bad += 1;
            println!("FOCUSED MISMATCH bits {:08x} value {:e}: m42 {} fast {}", f.to_bits(), f, round_m42(f), round_fast(f));
        }
    }
    (vals.len() as u64, bad)
}

/// Small deterministic generator (xorshift64*), no external crates.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn twips(&mut self) -> i32 {
        match self.next() % 6 {
            0 => (self.next() % 41) as i32 - 20,                    // near zero
            1 => (self.next() % 20001) as i32 - 10000,              // on-screen
            2 => (self.next() % 2_000_001) as i32 - 1_000_000,      // large
            3 => self.next() as i32,                                // anywhere in i32
            4 => ((self.next() % 2) as i32 * 2 - 1) * (1 << (self.next() % 31)), // powers of two
            _ => (self.next() % 8_388_609) as i32 - 4_194_304,      // up to 2^22
        }
    }
    fn matrix(&mut self) -> Matrix {
        let kind = self.next() % 8;
        let (sx, sy) = match kind {
            0 => (1.0, 1.0),
            1 => (1.0, 65540.0 / 65536.0),                          // Chronotron's level clip
            2 => (-1.0, 1.0),                                       // mirrored
            3 => (self.unit() * 4.0 - 2.0, self.unit() * 4.0 - 2.0),
            4 => (self.unit() * 1e-4, self.unit() * 1e-4),          // tiny
            5 => (self.unit() * 2e4 - 1e4, self.unit() * 2e4 - 1e4), // huge
            6 => (0.0, 0.0),
            _ => (self.unit() * 0.1, -self.unit() * 3.0),
        };
        let rot = if self.next() % 2 == 0 { 0.0 } else { self.unit() * std::f32::consts::TAU };
        let (c, s) = (rot.cos(), rot.sin());
        Matrix { a: sx * c, b: sx * s, c: -sy * s, d: sy * c, tx: Twips::new(self.twips()), ty: Twips::new(self.twips()) }
    }
    fn rect(&mut self) -> Rectangle<Twips> {
        let (x0, y0) = (self.twips() / 2, self.twips() / 2);
        let (w, h) = ((self.next() % 40001) as i32, (self.next() % 40001) as i32);
        Rectangle { x_min: Twips::new(x0), y_min: Twips::new(y0), x_max: Twips::new(x0.saturating_add(w)), y_max: Twips::new(y0.saturating_add(h)) }
    }
}

fn eqm(a: &Matrix, b: &Matrix) -> bool {
    a.a.to_bits() == b.a.to_bits() && a.b.to_bits() == b.b.to_bits() && a.c.to_bits() == b.c.to_bits() && a.d.to_bits() == b.d.to_bits() && a.tx == b.tx && a.ty == b.ty
}

fn operations(cases: u64) -> [u64; 6] {
    // [cases, old-vs-fast mismatches, operator-vs-reference mismatches, nested chains, 1-twip sweeps, sweep mismatches]
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out = [0u64; 6];
    for _ in 0..cases {
        let (m, n) = (r.matrix(), r.matrix());
        let p = Point::new(Twips::new(r.twips()), Twips::new(r.twips()));
        let d = PointDelta::new(Twips::new(r.twips()), Twips::new(r.twips()));
        let rc = r.rect();
        out[0] += 1;
        let (po, pf) = (mul_point(round_m42, &m, p), mul_point(round_fast, &m, p));
        let (doo, df) = (mul_delta(round_m42, &m, d), mul_delta(round_fast, &m, d));
        let (mo, mf) = (mul_matrix(round_m42, &m, &n), mul_matrix(round_fast, &m, &n));
        let (ro, rf) = (mul_rect(round_m42, &m, rc), mul_rect(round_fast, &m, rc));
        if po != pf || doo != df || !eqm(&mo, &mf) || ro != rf {
            out[1] += 1;
        }
        // the operators compiled into this build (either rounding) against the reference copies
        if m * p != pf || m * d != df || !eqm(&(m * n), &mf) || m * rc != rf {
            out[2] += 1;
        }
    }
    // nested transforms: parent chains of 2-6 matrices, then a child's bounds, both groupings
    for _ in 0..cases / 4 {
        let k = 2 + (r.next() % 5) as usize;
        let ms: Vec<Matrix> = (0..k).map(|_| r.matrix()).collect();
        let rc = r.rect();
        let (mut ao, mut af) = (Matrix::IDENTITY, Matrix::IDENTITY);
        for m in &ms {
            ao = mul_matrix(round_m42, &ao, m);
            af = mul_matrix(round_fast, &af, m);
        }
        out[3] += 1;
        if !eqm(&ao, &af) || mul_rect(round_m42, &ao, rc) != mul_rect(round_fast, &af, rc) {
            out[1] += 1;
        }
    }
    // an object moving one twip per step under a fixed parent chain, near collision boundaries
    for _ in 0..200 {
        let (m, rc) = (r.matrix(), r.rect());
        let start = r.twips() / 4;
        for i in 0..2000 {
            let mv = Matrix { tx: Twips::new(start.wrapping_add(i)), ..Matrix::IDENTITY };
            let (o, f) = (mul_rect(round_m42, &mul_matrix(round_m42, &m, &mv), rc), mul_rect(round_fast, &mul_matrix(round_fast, &m, &mv), rc));
            out[4] += 1;
            if o != f {
                out[5] += 1;
            }
        }
    }
    out
}

fn bench() {
    let mut r = Rng(42);
    let vals: Vec<f32> = (0..1 << 20).map(|_| (r.unit() * 2.0 - 1.0) * 200_000.0).collect();
    for (name, f) in [("round_m42", round_m42 as fn(f32) -> i32), ("round_fast", round_fast as fn(f32) -> i32)] {
        let mut best = f64::MAX;
        for _ in 0..7 {
            let t = Instant::now();
            let mut acc = 0i64;
            for &v in &vals {
                acc = acc.wrapping_add(f(black_box(v)) as i64);
            }
            black_box(acc);
            best = best.min(t.elapsed().as_secs_f64());
        }
        println!("bench {name:10}: {:.2} ns/op (best of 7, 1 Mi values, through a fn pointer)", best * 1e9 / vals.len() as f64);
    }
    let ms: Vec<Matrix> = (0..4096).map(|_| r.matrix()).collect();
    let rs: Vec<Rectangle<Twips>> = (0..4096).map(|_| r.rect()).collect();
    let mut best = f64::MAX;
    for _ in 0..7 {
        let t = Instant::now();
        let mut acc = 0i64;
        for _ in 0..64 {
            for (m, rc) in ms.iter().zip(&rs) {
                let b = black_box(*m) * black_box(*rc);
                acc = acc.wrapping_add(b.x_min.get() as i64);
            }
        }
        black_box(acc);
        best = best.min(t.elapsed().as_secs_f64());
    }
    println!("bench Matrix * Rectangle operator (this build's rounding): {:.2} ns/op", best * 1e9 / (64.0 * 4096.0));
    let mut best = f64::MAX;
    for _ in 0..7 {
        let t = Instant::now();
        let mut acc = 0i64;
        for _ in 0..64 {
            for w in ms.windows(2) {
                let m = black_box(w[0]) * black_box(w[1]);
                acc = acc.wrapping_add(m.tx.get() as i64);
            }
        }
        black_box(acc);
        best = best.min(t.elapsed().as_secs_f64());
    }
    println!("bench Matrix * Matrix operator (this build's rounding): {:.2} ns/op", best * 1e9 / (64.0 * 4095.0));
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let threads = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(8u64);
    let cases = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(2_000_000u64);
    println!("build rounding: {}", if cfg!(feature = "old-round") { "M42 (old-round feature)" } else { "M43 inline" });
    let t = Instant::now();
    let (n, first) = exhaustive(threads);
    println!("exhaustive: all 4294967296 f32 bit patterns, mismatches {n} ({:.1} s, {threads} threads) first {:08x?}", t.elapsed().as_secs_f64(), first);
    // Ruffle's own test_round_to_i32 expectations (render/src/matrix.rs; that test module needs the `approx`
    // dev-dependency, which is not available offline), applied to both forms.
    let upstream: [(f32, i32); 28] = [(0.0, 0), (2.0, 2), (2.1, 2), (2.5, 2), (2.9, 3), (3.0, 3), (3.1, 3), (3.5, 4), (3.9, 4), (4.0, 4),
        (-2.0, -2), (-2.1, -2), (-2.5, -2), (-2.9, -3), (-3.0, -3), (-3.1, -3), (-3.5, -4), (-3.9, -4), (-4.0, -4),
        (f32::NAN, 0), (f32::INFINITY, 0), (f32::NEG_INFINITY, 0), (-2147483520.0, -2147483520), (-2147483648.0, i32::MIN),
        (-2147483904.0, i32::MIN), (2147483520.0, 2147483520), (2147483648.0, i32::MIN), (2147483904.0, i32::MIN)];
    let mut ub = 0;
    for (v, want) in upstream {
        for (name, f) in [("m42", round_m42 as fn(f32) -> i32), ("fast", round_fast as fn(f32) -> i32)] {
            if f(v) != want {
                ub += 1;
                println!("UPSTREAM ASSERT FAILED {name}({v:e}) = {} want {want}", f(v));
            }
        }
    }
    println!("upstream test_round_to_i32: {} assertions x 2 forms, failures {ub}", upstream.len());
    let (fc, fb) = focused();
    let fb = fb + ub;
    println!("focused: {fc} values (every tie and neighbours for |k| <= 2^24, powers of two, i32 limits, specials), mismatches {fb}");
    let t = Instant::now();
    let o = operations(cases);
    println!("operations: {} random point/delta/matrix/rect cases, old-vs-fast mismatches {} (incl. {} nested chains), operator-vs-reference mismatches {}, 1-twip sweep steps {} mismatches {} ({:.1} s)",
        o[0], o[1], o[3], o[2], o[4], o[5], t.elapsed().as_secs_f64());
    bench();
    let total = n + fb + o[1] + o[2] + o[5];
    println!("RESULT: {}", if total == 0 { "PASS (0 mismatches)" } else { "FAIL" });
    std::process::exit(if total == 0 { 0 } else { 1 });
}
