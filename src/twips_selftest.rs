//! WiiFlash Mission 43: on-device check and micro-timing of the twips rounding (M42 function vs M43 inline form).
//! Runs once at startup on the main thread (never in an interrupt), about 0.4 M values; the Performance Recorder
//! report prints the result. The PC tool twips-check-m43 does the exhaustive 2^32 check; this one confirms that the
//! Wii's own FPU (its FPSCR mode, non-IEEE mode, fadds) gives identical results, and how long each form takes.
use ruffle_render::matrix::wiiflash_m43::{round_fast, round_m42};
use std::hint::black_box;
use std::sync::Mutex;

pub struct Result {
    pub values: u32,
    pub mismatches: u32,
    pub first_bad_bits: u32,
    pub ns_old: u32,
    pub ns_fast: u32,
    pub ms_total: u32,
}

pub(crate) static RESULT: Mutex<Option<Result>> = Mutex::new(None);

/// Values: 262,144 bit patterns spread over all 2^32 (stride 16,411, odd, so all exponents and both signs), every
/// k + 0.5 tie with its two neighbouring floats for |k| < 20,000, and specials / range limits.
fn for_each_value(mut f: impl FnMut(f32)) -> u32 {
    let mut n = 0u32;
    let mut bits = 0u32;
    for _ in 0..262_144u32 {
        f(f32::from_bits(bits));
        bits = bits.wrapping_add(16_411 * 16_381);
        n += 1;
    }
    for k in -20_000i32..20_000 {
        let t = k as f32 + 0.5;
        for b in [t.to_bits(), t.to_bits().wrapping_add(1), t.to_bits().wrapping_sub(1)] {
            f(f32::from_bits(b));
            n += 1;
        }
    }
    for v in [0.0f32, -0.0, f32::from_bits(1), f32::from_bits(0x8000_0001), f32::MIN_POSITIVE, f32::MAX, f32::MIN,
        f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 8_388_607.5, -8_388_607.5, 8_388_608.0, -8_388_608.0, 2_147_483_520.0,
        -2_147_483_520.0, 2_147_483_648.0, -2_147_483_648.0, 2_147_483_904.0, -2_147_483_904.0, 0.49999997, -0.49999997] {
        f(v);
        n += 1;
    }
    n
}

pub fn run() {
    let start = std::time::Instant::now();
    let (mut mismatches, mut first_bad_bits) = (0u32, 0u32);
    let values = for_each_value(|v| {
        if round_m42(v) != round_fast(v) {
            if mismatches == 0 {
                first_bad_bits = v.to_bits();
            }
            mismatches += 1;
        }
    });
    // Timing: 65,536 typical coordinates (within +-200,000 twips, fractional), each form 4 passes.
    let vals: Vec<f32> = (0..65_536u32).map(|i| ((i.wrapping_mul(2_654_435_761) >> 8) as f32 / 65_536.0 - 128.0) * 1_562.5).collect();
    let time = |f: fn(f32) -> i32| {
        let t = std::time::Instant::now();
        let mut acc = 0i32;
        for _ in 0..4 {
            for &v in &vals {
                acc = acc.wrapping_add(f(black_box(v)));
            }
        }
        black_box(acc);
        (t.elapsed().as_nanos() / (4 * vals.len() as u128)) as u32
    };
    let ns_old = time(round_m42);
    let ns_fast = time(round_fast);
    *RESULT.lock().unwrap() = Some(Result { values, mismatches, first_bad_bits, ns_old, ns_fast, ms_total: start.elapsed().as_millis() as u32 });
}

pub fn line() -> String {
    match &*RESULT.lock().unwrap() {
        Some(r) => format!(
            "  Twips rounding self-test (M43, this Wii's FPU): {} values, mismatches {}{} | M42 rintf form {} ns/op, M43 inline form {} ns/op (through a call) | active: {} | {} ms at startup",
            r.values, r.mismatches, if r.mismatches > 0 { format!(" (first bits {:08x})", r.first_bad_bits) } else { String::new() },
            r.ns_old, r.ns_fast, if cfg!(feature = "old-round") { "M42 form (old-round build)" } else { "M43 inline form" }, r.ms_total),
        None => "  Twips rounding self-test (M43): not run".to_string(),
    }
}
