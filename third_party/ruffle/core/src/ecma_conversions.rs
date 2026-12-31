//! ECMA-262 compliant numerical conversions

/// Converts an `f64` to a `u8` with ECMAScript `ToUInt8` wrapping behavior.
/// The value will be wrapped modulo 2^8.
pub fn f64_to_wrapping_u8(n: f64) -> u8 {
    if n > -2147483649.0 && n < 2147483648.0 {
        return n as i32 as u8; // Mission 155 (D5): see f64_to_wrapping_u32
    }
    if !n.is_finite() {
        0
    } else {
        n.trunc().rem_euclid(256.0) as u8
    }
}

/// Converts an `f64` to a `u16` with ECMAScript `ToUInt16` wrapping behavior.
/// The value will be wrapped modulo 2^16.
pub fn f64_to_wrapping_u16(n: f64) -> u16 {
    if n > -2147483649.0 && n < 2147483648.0 {
        return n as i32 as u16; // Mission 155 (D5): see f64_to_wrapping_u32
    }
    if !n.is_finite() {
        0
    } else {
        n.trunc().rem_euclid(65536.0) as u16
    }
}

/// Converts an `f64` to an `i16` with ECMAScript wrapping behavior.
/// The value will be wrapped in the range [-2^15, 2^15).
pub fn f64_to_wrapping_i16(n: f64) -> i16 {
    f64_to_wrapping_u16(n) as i16
}

/// Converts an `f64` to a `u32` with ECMAScript `ToUInt32` wrapping behavior.
/// The value will be wrapped modulo 2^32.
#[expect(clippy::unreadable_literal)]
pub fn f64_to_wrapping_u32(n: f64) -> u32 {
    // WiiFlash Mission 155 (D5): in i32 range wrapping is plain truncation (NaN fails the test). `trunc` and
    // `rem_euclid` are library calls on the Wii (no such instructions).
    if n > -2147483649.0 && n < 2147483648.0 {
        return n as i32 as u32;
    }
    if !n.is_finite() {
        0
    } else {
        n.trunc().rem_euclid(4294967296.0) as u32
    }
}

/// Converts an `f64` to an `i32` with ECMAScript `ToInt32` wrapping behavior.
/// The value will be wrapped in the range [-2^31, 2^31).
pub fn f64_to_wrapping_i32(n: f64) -> i32 {
    cfg_select! {
        target_arch = "aarch64" => {
            if std::arch::is_aarch64_feature_detected!("jsconv") {
                // SAFETY: the `jsconv` target feature was just verified to be available above,
                // so the `fjcvtzs` instruction used by `__jcvt` is available.
                unsafe { std::arch::aarch64::__jcvt(n) }
            } else {
                f64_to_wrapping_i32_generic(n)
            }
        }
        _ => f64_to_wrapping_i32_generic(n),
    }
}

fn f64_to_wrapping_i32_generic(n: f64) -> i32 {
    f64_to_wrapping_u32(n) as i32
}

/// Implements the IEEE-754 "Round to nearest, ties to even" rounding rule.
/// (e.g., both 1.5 and 2.5 will round to 2).
/// This also clamps out-of-range values and NaN to `i32::MIN`.
pub fn round_to_even(n: f64) -> i32 {
    let out = n.round_ties_even();
    // Clamp out-of-range values to `i32::MIN`.
    if out.is_finite() && out <= i32::MAX.into() {
        out as i32
    } else {
        i32::MIN
    }
}

#[cfg(test)]
mod test {
    #[test]
    fn wrapping_u16() {
        use super::f64_to_wrapping_u16;
        assert_eq!(f64_to_wrapping_u16(0.0), 0);
        assert_eq!(f64_to_wrapping_u16(1.0), 1);
        assert_eq!(f64_to_wrapping_u16(-1.0), 65535);
        assert_eq!(f64_to_wrapping_u16(123.1), 123);
        assert_eq!(f64_to_wrapping_u16(66535.9), 999);
        assert_eq!(f64_to_wrapping_u16(-9980.7), 55556);
        assert_eq!(f64_to_wrapping_u16(-196608.0), 0);
        assert_eq!(f64_to_wrapping_u16(f64::NAN), 0);
        assert_eq!(f64_to_wrapping_u16(f64::INFINITY), 0);
        assert_eq!(f64_to_wrapping_u16(f64::NEG_INFINITY), 0);
    }

    #[test]

    fn wrapping_i16() {
        use super::f64_to_wrapping_i16;
        assert_eq!(f64_to_wrapping_i16(0.0), 0);
        assert_eq!(f64_to_wrapping_i16(1.0), 1);
        assert_eq!(f64_to_wrapping_i16(-1.0), -1);
        assert_eq!(f64_to_wrapping_i16(123.1), 123);
        assert_eq!(f64_to_wrapping_i16(32768.9), -32768);
        assert_eq!(f64_to_wrapping_i16(-32769.9), 32767);
        assert_eq!(f64_to_wrapping_i16(-33268.1), 32268);
        assert_eq!(f64_to_wrapping_i16(-196608.0), 0);
        assert_eq!(f64_to_wrapping_i16(f64::NAN), 0);
        assert_eq!(f64_to_wrapping_i16(f64::INFINITY), 0);
        assert_eq!(f64_to_wrapping_i16(f64::NEG_INFINITY), 0);
    }

    #[test]
    fn wrapping_u32() {
        use super::f64_to_wrapping_u32;
        assert_eq!(f64_to_wrapping_u32(0.0), 0);
        assert_eq!(f64_to_wrapping_u32(1.0), 1);
        assert_eq!(f64_to_wrapping_u32(-1.0), 4294967295);
        assert_eq!(f64_to_wrapping_u32(123.1), 123);
        assert_eq!(f64_to_wrapping_u32(4294968295.9), 999);
        assert_eq!(f64_to_wrapping_u32(-4289411740.3), 5555556);
        assert_eq!(f64_to_wrapping_u32(-12884901888.0), 0);
        assert_eq!(f64_to_wrapping_u32(f64::NAN), 0);
        assert_eq!(f64_to_wrapping_u32(f64::INFINITY), 0);
        assert_eq!(f64_to_wrapping_u32(f64::NEG_INFINITY), 0);
    }

    #[test]
    fn wrapping_i32() {
        use super::f64_to_wrapping_i32;
        assert_eq!(f64_to_wrapping_i32(0.0), 0);
        assert_eq!(f64_to_wrapping_i32(1.0), 1);
        assert_eq!(f64_to_wrapping_i32(-1.0), -1);
        assert_eq!(f64_to_wrapping_i32(123.1), 123);
        assert_eq!(f64_to_wrapping_i32(4294968295.9), 999);
        assert_eq!(f64_to_wrapping_i32(2147484648.3), -2147482648);
        assert_eq!(f64_to_wrapping_i32(-8589934591.2), 1);
        assert_eq!(f64_to_wrapping_i32(4294966896.1), -400);
        assert_eq!(f64_to_wrapping_i32(f64::NAN), 0);
        assert_eq!(f64_to_wrapping_i32(f64::INFINITY), 0);
        assert_eq!(f64_to_wrapping_i32(f64::NEG_INFINITY), 0);
    }

    #[test]
    fn test_round_to_even() {
        use super::round_to_even;
        assert_eq!(round_to_even(0.0), 0);
        assert_eq!(round_to_even(2.0), 2);
        assert_eq!(round_to_even(2.1), 2);
        assert_eq!(round_to_even(2.5), 2);
        assert_eq!(round_to_even(2.9), 3);
        assert_eq!(round_to_even(3.0), 3);
        assert_eq!(round_to_even(3.1), 3);
        assert_eq!(round_to_even(3.5), 4);
        assert_eq!(round_to_even(3.9), 4);
        assert_eq!(round_to_even(4.0), 4);
        assert_eq!(round_to_even(-2.0), -2);
        assert_eq!(round_to_even(-2.1), -2);
        assert_eq!(round_to_even(-2.5), -2);
        assert_eq!(round_to_even(-2.9), -3);
        assert_eq!(round_to_even(-3.0), -3);
        assert_eq!(round_to_even(-3.1), -3);
        assert_eq!(round_to_even(-3.5), -4);
        assert_eq!(round_to_even(-3.9), -4);
        assert_eq!(round_to_even(-4.0), -4);
        assert_eq!(round_to_even(f64::NAN), i32::MIN);
        assert_eq!(round_to_even(f64::INFINITY), i32::MIN);
        assert_eq!(round_to_even(f64::NEG_INFINITY), i32::MIN);
        assert_eq!(round_to_even(-2147483648f64), i32::MIN);
        assert_eq!(round_to_even(-2247483648f64), i32::MIN);
        assert_eq!(round_to_even(2147483647f64), i32::MAX);
        assert_eq!(round_to_even(2247483647f64), i32::MIN);
    }
}

/// `a % b` (IEEE remainder as `fmod`). WiiFlash Mission 155 (D5): whole positive numbers by an integer division; `fmod`
/// is a bit-by-bit library loop on the Wii. (0 and negative dividends keep the library: the sign of a zero result.)
#[inline]
pub fn wiiflash_rem(a: f64, b: f64) -> f64 {
    if a > 0.0 && a < 2147483648.0 && b >= 1.0 && b < 2147483648.0 {
        let (x, y) = (a as i32, b as i32);
        if x as f64 == a && y as f64 == b {
            return (x % y) as f64;
        }
    }
    a % b
}

/// `x.floor()` (WiiFlash Mission 155, D5): through an i32 when it fits, without the library call.
#[inline]
pub fn wiiflash_floor(x: f64) -> f64 {
    if x != 0.0 && x > -2147483648.0 && x < 2147483648.0 {
        let t = x as i32 as f64; // towards zero
        return if t > x { t - 1.0 } else { t };
    }
    x.floor()
}

#[cfg(test)]
mod wiiflash_m155_tests {
    use super::*;
    #[test]
    fn m155_same_floor() {
        let mut v = vec![0.0, -0.0, 0.3, -0.3, 1.0, -1.0, 1.5, -1.5, 2147483647.5, -2147483647.5, 2147483648.0, -2147483648.0, -2147483648.5, 1e300,
            -1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MIN_POSITIVE, -f64::MIN_POSITIVE, 0.49999999999999994, 0.5];
        let mut x = 0x1234_5678_9abc_def1u64;
        for _ in 0..500_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push(f64::from_bits(x));
            v.push((x as i64 >> 24) as f64 / 256.0);
        }
        for x in v {
            assert_eq!(wiiflash_floor(x).to_bits(), x.floor().to_bits(), "{x:?}");
        }
    }
    #[test]
    fn m155_same_remainder() {
        let v = [0.0, -0.0, 0.5, 1.0, 1.5, 2.0, 3.0, 7.0, 360.0, 1e9, 2147483647.0, 2147483648.0, 4294967296.0, 1e300,
            f64::NAN, f64::INFINITY, f64::MIN_POSITIVE, 2147483646.5];
        for a in v {
            for b in v {
                for (a, b) in [(a, b), (-a, b), (a, -b), (-a, -b)] {
                    assert_eq!(wiiflash_rem(a, b).to_bits(), (a % b).to_bits(), "{a:?} {b:?}");
                }
            }
        }
    }
    /// The conversions before Mission 155 (D5).
    fn old(n: f64, m: f64) -> f64 {
        if n.is_finite() { n.trunc().rem_euclid(m) } else { 0.0 }
    }
    #[test]
    fn m155_same_conversions() {
        let mut v = vec![0.0, -0.0, 0.5, -0.5, 0.99999, -0.99999, 1.0, -1.0, 255.5, -255.5, 256.0, 65535.9, -65536.0];
        for b in [2147483647.0f64, 2147483648.0, 2147483649.0, 4294967295.0, 4294967296.0, 1e10, 1e15, 9007199254740993.0, 1e300] {
            for d in [-1.0, -0.5, -0.0001, 0.0, 0.0001, 0.5, 1.0] {
                v.push(b + d);
                v.push(-(b + d));
            }
            v.push(b.next_up());
            v.push(b.next_down());
            v.push((-b).next_up());
            v.push((-b).next_down());
        }
        v.extend([f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MIN_POSITIVE]);
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..2_000_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push(f64::from_bits(x));
            v.push((x as i64 >> 20) as f64 / 4096.0);
        }
        for n in v {
            assert_eq!(f64_to_wrapping_u32(n), old(n, 4294967296.0) as u32, "{n:?}");
            assert_eq!(f64_to_wrapping_i32(n), old(n, 4294967296.0) as u32 as i32, "{n:?}");
            assert_eq!(f64_to_wrapping_u16(n), old(n, 65536.0) as u16, "{n:?}");
            assert_eq!(f64_to_wrapping_u8(n), old(n, 256.0) as u8, "{n:?}");
        }
    }
}
