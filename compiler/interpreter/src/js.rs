//! ECMAScript numeric conversions used by Core intrinsics. Each function cites
//! the specification operation it implements.

/// IsValidIntegerIndex for a typed array of length `len` (ECMA-262 10.4.5.14),
/// applied to a numeric key: integral, not -0-distinguished, in `[0, len)`.
pub fn integer_index(idx: f64, len: usize) -> Option<usize> {
    if !idx.is_finite() || idx.trunc() != idx {
        return None;
    }
    // -0 is a valid index for element 0: CanonicalNumericIndexString("0") = 0
    // because ToPropertyKey(-0) is "0".
    if idx < 0.0 || idx >= len as f64 {
        return None;
    }
    Some(idx as usize)
}

/// ToInt32 (ECMA-262 7.1.6).
pub fn to_int32(x: f64) -> i32 {
    to_uint32(x) as i32
}

/// ToUint32 (ECMA-262 7.1.7).
pub fn to_uint32(x: f64) -> u32 {
    if !x.is_finite() {
        return 0;
    }
    let t = x.trunc();
    // fmod is exact, so this is the mathematical t modulo 2^32.
    let m = t.rem_euclid(4294967296.0);
    m as u32
}

/// ToIntegerOrInfinity (ECMA-262 7.1.5).
pub fn to_integer_or_infinity(x: f64) -> f64 {
    if x.is_nan() {
        0.0
    } else if x.is_infinite() {
        x
    } else {
        let t = x.trunc();
        if t == 0.0 { 0.0 } else { t }
    }
}

/// The relative-index clamping used by `subarray` and `slice`
/// (ECMA-262 23.2.3.30): returns `[begin, end)` within `[0, len]`.
pub fn relative_range(begin: f64, end: f64, len: usize) -> (usize, usize) {
    let clamp = |rel: f64| -> usize {
        let rel = to_integer_or_infinity(rel);
        let lenf = len as f64;
        if rel == f64::NEG_INFINITY {
            0
        } else if rel < 0.0 {
            (lenf + rel).max(0.0) as usize
        } else {
            rel.min(lenf) as usize
        }
    };
    let lo = clamp(begin);
    let hi = clamp(end).max(lo);
    (lo, hi)
}

/// `Math.min` of two numbers: NaN-propagating, and -0 is below +0.
pub fn math_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a < b { a } else { b }
}

/// `Math.max` of two numbers: NaN-propagating, and +0 is above -0.
pub fn math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_positive() { a } else { b };
    }
    if a > b { a } else { b }
}

/// Number::toString(10) (ECMA-262 6.1.6.1.20).
pub fn number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x < 0.0 {
        return format!("-{}", number_to_string(-x));
    }
    if x.is_infinite() {
        return "Infinity".into();
    }
    // Rust's `{:e}` prints the shortest digit string that round-trips.
    let sci = format!("{x:e}");
    let (mant, exp) = sci.split_once('e').unwrap();
    let mut digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exp.parse::<i32>().unwrap() + 1;
    digits = break_tie_to_even(x, digits, n);
    if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let sign = if e >= 0 { "+" } else { "-" };
        if k == 1 {
            format!("{digits}e{sign}{}", e.abs())
        } else {
            format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs())
        }
    }
}

/// ECMA-262 picks the closest shortest digit string `s`, and the even one
/// when two are equally close. Rust's shortest formatting does not promise
/// the even choice, so check the neighbors of the last digit.
fn break_tie_to_even(x: f64, digits: String, n: i32) -> String {
    let k = digits.len();
    let Ok(s) = digits.parse::<u64>() else { return digits };
    if s % 2 == 0 {
        return digits;
    }
    let exact = exact_decimal(x);
    for t in [s.wrapping_sub(1), s + 1] {
        let ts = t.to_string();
        if ts.len() != k {
            continue;
        }
        // Does `t` also round-trip to x?
        let text = format!("{}.{}e{}", &ts[..1], &ts[1..], n - 1);
        if text.parse::<f64>().ok() != Some(x) {
            continue;
        }
        // Is x exactly halfway between s and t?
        let mid = (s.min(t) as u128) * 10 + 5;
        let mid = trim_zeros(mid.to_string());
        if exact == (mid, n - 1) {
            return ts;
        }
    }
    digits
}

/// The exact decimal value of `x > 0` as (significant digits, exponent of
/// the first digit).
fn exact_decimal(x: f64) -> (String, i32) {
    let s = format!("{x:.1100e}");
    let (m, e) = s.split_once('e').unwrap();
    let d: String = m.chars().filter(|c| *c != '.').collect();
    (trim_zeros(d), e.parse().unwrap())
}

fn trim_zeros(s: String) -> String {
    let t = s.trim_end_matches('0');
    if t.is_empty() { "0".into() } else { t.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_strings_match_javascript() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.5, "-1.5"),
            (4294967295.0, "4294967295"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-7, "1e-7"),
            (0.000001, "0.000001"),
            (1.5e-7, "1.5e-7"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (9007199254740991.0 / 6.0, "1501199875790165.2"),
        ];
        for (x, s) in cases {
            assert_eq!(number_to_string(*x), *s, "{x:?}");
        }
    }

    #[test]
    fn int32_conversions() {
        assert_eq!(to_int32(4294967295.0), -1);
        assert_eq!(to_uint32(-1.0), 4294967295);
        assert_eq!(to_int32(2147483648.0), -2147483648);
        assert_eq!(to_int32(f64::NAN), 0);
        assert_eq!(to_int32(-0.5), 0);
        assert_eq!(to_uint32(1e20), (1e20f64 % 4294967296.0) as u32);
    }

    #[test]
    fn subarray_clamping() {
        assert_eq!(relative_range(-2.0, f64::INFINITY, 5), (3, 5));
        assert_eq!(relative_range(3.0, 1.0, 5), (3, 3));
        assert_eq!(relative_range(f64::NAN, 2.5, 5), (0, 2));
        assert_eq!(relative_range(f64::NEG_INFINITY, -1.0, 5), (0, 4));
    }

    #[test]
    fn integer_index_rules() {
        assert_eq!(integer_index(-0.0, 3), Some(0));
        assert_eq!(integer_index(1.5, 3), None);
        assert_eq!(integer_index(3.0, 3), None);
        assert_eq!(integer_index(f64::NAN, 3), None);
        assert_eq!(integer_index(-1.0, 3), None);
    }
}
