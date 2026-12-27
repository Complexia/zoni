//! IEEE-754 binary64 and JavaScript number semantics as SMT-LIB terms.
//!
//! Every function here builds a term over `Float64` (Z3's FloatingPoint
//! theory) that must agree exactly with the reference interpreter, including
//! NaN, signed zeros and infinities. The unit tests below check each one
//! against the interpreter on edge values.

pub const SORT: &str = "Float64";

pub fn lit(v: f64) -> String {
    format!("((_ to_fp 11 53) #x{:016x})", v.to_bits())
}

pub fn nan() -> String {
    "(_ NaN 11 53)".into()
}

pub fn zero() -> String {
    "(_ +zero 11 53)".into()
}

/// An integer term converted with round-to-nearest-even, as `i as f64`.
pub fn from_int(x: &str) -> String {
    format!("((_ to_fp 11 53) RNE (to_real {x}))")
}

pub fn neg(x: &str) -> String {
    format!("(fp.neg {x})")
}

pub fn abs(x: &str) -> String {
    format!("(fp.abs {x})")
}

pub fn floor(x: &str) -> String {
    format!("(fp.roundToIntegral RTN {x})")
}

pub fn trunc(x: &str) -> String {
    format!("(fp.roundToIntegral RTZ {x})")
}

/// `+ - * /` round to nearest, ties to even. `%` is C's `fmod` (the
/// JavaScript remainder): exact, with the sign of the dividend.
pub fn arith(op: &str, x: &str, y: &str) -> String {
    match op {
        "+" => format!("(fp.add RNE {x} {y})"),
        "-" => format!("(fp.sub RNE {x} {y})"),
        "*" => format!("(fp.mul RNE {x} {y})"),
        "/" => format!("(fp.div RNE {x} {y})"),
        "%" => {
            // IEEE remainder rounds the quotient to nearest; fmod truncates.
            // They differ by one |y| exactly when the signs disagree, and
            // the corrected value is exactly representable.
            let r = format!("(fp.rem {x} {y})");
            format!(
                "(let ((r {r})) (ite (and (not (fp.isZero r)) (not (fp.isNaN r)) (xor (fp.isNegative r) (fp.isNegative {x}))) \
                 (fp.add RNE r (ite (fp.isNegative {x}) (fp.neg (fp.abs {y})) (fp.abs {y}))) r))"
            )
        }
        _ => unreachable!("not an f64 operator: {op}"),
    }
}

/// IEEE comparisons: NaN compares false, except `!=`; `-0 == +0`.
pub fn cmp(op: &str, x: &str, y: &str) -> String {
    match op {
        "==" => format!("(fp.eq {x} {y})"),
        "!=" => format!("(not (fp.eq {x} {y}))"),
        "<" => format!("(fp.lt {x} {y})"),
        "<=" => format!("(fp.leq {x} {y})"),
        ">" => format!("(fp.gt {x} {y})"),
        ">=" => format!("(fp.geq {x} {y})"),
        _ => unreachable!("not a comparison: {op}"),
    }
}

/// `1 / x > 0`, without the division: `x` is +0 or positive and finite
/// (`1 / +Infinity` is +0, and NaN compares false).
pub fn recip_positive(x: &str) -> String {
    format!("(and (fp.isPositive {x}) (not (fp.isInfinite {x})))")
}

/// `x` is finite and integral.
pub fn is_integral(x: &str) -> String {
    format!("(and (not (fp.isNaN {x})) (not (fp.isInfinite {x})) (fp.eq {x} (fp.roundToIntegral RTZ {x})))")
}

/// The integer value of an integral `x` (meaningful only when it is).
pub fn to_int(x: &str) -> String {
    format!("(to_int (fp.to_real {x}))")
}

/// The integer value of `x as T` for an integer type of `bits` bits, when
/// `cast_ok` holds (then the conversion toward zero is exact). Stated with
/// bit-vector conversions, which Z3 relates to bounds on `x` far more
/// easily than `fp.to_real`.
pub fn cast_value(x: &str, bits: u32, signed: bool) -> String {
    if signed {
        format!("(sbv_to_int ((_ fp.to_sbv {bits}) RTZ {x}))")
    } else {
        format!("(ubv_to_int ((_ fp.to_ubv {bits}) RTZ {x}))")
    }
}

/// `x as T` for an integer type in `[lo, hi]`: defined when `x` is integral
/// and in range (the conversion traps otherwise).
///
/// Stated in floating point alone, so the solver need not relate `Float64`
/// to the reals: for integral `x`, `lo <= x <= hi` is `lo <= x < hi + 1`.
/// Both `lo` and `hi + 1` are zero or a power of two for every integer
/// type, so they are exact as `f64`; this is checked here.
pub fn cast_ok(x: &str, lo: i128, hi: i128) -> String {
    let (flo, fhi) = (lo as f64, (hi + 1) as f64);
    assert!(flo as i128 == lo && fhi as i128 == hi + 1, "cast bounds [{lo}, {hi}] are not exact in f64");
    format!("(and {} (fp.geq {x} {}) (fp.lt {x} {}))", is_integral(x), lit(flo), lit(fhi))
}

/// ECMAScript ToUint32, as an integer in `[0, 2^32)`.
pub fn to_uint32(x: &str) -> String {
    format!("(ite (or (fp.isNaN {x}) (fp.isInfinite {x})) 0 (mod (to_int (fp.to_real (fp.roundToIntegral RTZ {x}))) 4294967296))")
}

/// ECMAScript ToInt32, as an integer in `[-2^31, 2^31)`.
pub fn to_int32(x: &str) -> String {
    format!("(let ((u {})) (ite (>= u 2147483648) (- u 4294967296) u))", to_uint32(x))
}

/// The element index of a JavaScript integer-indexed read, and whether the
/// read hits an element (`-0` reads element 0).
pub fn index(x: &str, len: &str) -> (String, String) {
    let ok = format!("(and {} (fp.geq {x} {}) (fp.lt {x} {}))", is_integral(x), zero(), from_int(len));
    (ok, to_int(x))
}

/// Relative-index clamping (`subarray(begin, end)`): an integer in `[0, len]`.
pub fn clamp_relative(x: &str, len: &str) -> String {
    // The default end is the constant Infinity: every query about a slice
    // would otherwise reason about floating point.
    if x == lit(f64::INFINITY) {
        return len.to_string();
    }
    let lf = from_int(len);
    format!(
        "(let ((t (ite (fp.isNaN {x}) {z} (fp.roundToIntegral RTZ {x})))) \
         (ite (fp.lt t {z}) (ite (fp.leq t (fp.neg {lf})) 0 (+ {len} (to_int (fp.to_real t)))) \
         (ite (fp.geq t {lf}) {len} (to_int (fp.to_real t)))))",
        z = zero()
    )
}

/// `Math.min` / `Math.max`: NaN-propagating, `-0 < +0`.
pub fn min_max(max: bool, x: &str, y: &str) -> String {
    let zeros = if max { format!("(ite (fp.isNegative {x}) {y} {x})") } else { format!("(ite (fp.isNegative {x}) {x} {y})") };
    let pick = if max { format!("(ite (fp.gt {x} {y}) {x} {y})") } else { format!("(ite (fp.lt {x} {y}) {x} {y})") };
    format!("(ite (or (fp.isNaN {x}) (fp.isNaN {y})) {} (ite (and (fp.isZero {x}) (fp.isZero {y})) {zeros} {pick}))", nan())
}

/// Read back a model value given as `(fp.to_ieee_bv x)`: `#x...` or `#b...`.
/// The bits of a NaN are unspecified: ask `(fp.isNaN x)` first.
pub fn parse_bits(s: &str) -> Option<f64> {
    let s = s.trim();
    let bits = if let Some(h) = s.strip_prefix("#x") {
        u64::from_str_radix(h, 16).ok()?
    } else if let Some(b) = s.strip_prefix("#b") {
        u64::from_str_radix(b, 2).ok()?
    } else {
        return None;
    };
    Some(f64::from_bits(bits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zoni_interp::js;

    const EDGES: &[f64] = &[
        0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 1.5, -2.5, 3.0, -3.0, 5.0, -7.0, 255.0, 1e308, -1e308, 5e-324, -5e-324,
        2147483648.0, -2147483649.0, 4294967301.0, 9007199254740993.0, 1e20, f64::INFINITY, f64::NEG_INFINITY, f64::NAN,
    ];

    struct Solver(crate::z3::Z3);

    impl Solver {
        fn new() -> Option<Solver> {
            let path = crate::z3::find()?;
            Some(Solver(crate::z3::Z3::start(&path, 20_000).ok()?))
        }
        fn f64_of(&mut self, t: &str) -> f64 {
            let v = self.0.values(&[format!("(fp.isNaN {t})"), format!("(fp.to_ieee_bv {t})")]);
            if v[0] == "true" {
                return f64::NAN;
            }
            parse_bits(&v[1]).unwrap_or_else(|| panic!("no bits for {t}: {v:?}"))
        }
        fn int_of(&mut self, t: &str) -> i128 {
            let v = self.0.values(&[t.to_string()]);
            crate::z3::parse_int(&v[0]).unwrap_or_else(|| panic!("no int for {t}: {v:?}"))
        }
        fn bool_of(&mut self, t: &str) -> bool {
            self.0.values(&[t.to_string()])[0] == "true"
        }
    }

    fn same(a: f64, b: f64) -> bool {
        a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
    }

    #[test]
    fn encoding_matches_interpreter() {
        let Some(mut z) = Solver::new() else {
            eprintln!("skipping: z3 not available (set ZONI_Z3)");
            return;
        };
        let _ = z.0.check();
        let mut n = 0;
        for &a in EDGES {
            let la = lit(a);
            let unary: [(&str, String, f64); 5] = [
                ("neg", neg(&la), -a),
                ("abs", abs(&la), a.abs()),
                ("floor", floor(&la), a.floor()),
                ("trunc", trunc(&la), a.trunc()),
                ("lit", la.clone(), a),
            ];
            for (name, t, want) in unary {
                let got = z.f64_of(&t);
                assert!(same(got, want), "{name}({a}): got {got}, want {want}");
                n += 1;
            }
            assert_eq!(z.int_of(&to_uint32(&la)), js::to_uint32(a) as i128, "ToUint32({a})");
            assert_eq!(z.int_of(&to_int32(&la)), js::to_int32(a) as i128, "ToInt32({a})");
            for len in [0usize, 3, 7] {
                let (ok, k) = index(&la, &len.to_string());
                let want = js::integer_index(a, len);
                assert_eq!(z.bool_of(&ok), want.is_some(), "index({a}, {len})");
                if let Some(w) = want {
                    assert_eq!(z.int_of(&k), w as i128, "index({a}, {len})");
                }
                let (lo, _) = js::relative_range(a, f64::INFINITY, len);
                assert_eq!(z.int_of(&clamp_relative(&la, &len.to_string())), lo as i128, "clamp({a}, {len})");
                n += 3;
            }
            for &b in EDGES {
                let lb = lit(b);
                let ops: [(&str, f64); 5] = [("+", a + b), ("-", a - b), ("*", a * b), ("/", a / b), ("%", a % b)];
                for (op, want) in ops {
                    let got = z.f64_of(&arith(op, &la, &lb));
                    assert!(same(got, want), "{a} {op} {b}: got {got}, want {want}");
                }
                let cmps: [(&str, bool); 6] = [("==", a == b), ("!=", a != b), ("<", a < b), ("<=", a <= b), (">", a > b), (">=", a >= b)];
                for (op, want) in cmps {
                    assert_eq!(z.bool_of(&cmp(op, &la, &lb)), want, "{a} {op} {b}");
                }
                let got = z.f64_of(&min_max(false, &la, &lb));
                assert!(same(got, js::math_min(a, b)), "min({a}, {b}) = {got}");
                let got = z.f64_of(&min_max(true, &la, &lb));
                assert!(same(got, js::math_max(a, b)), "max({a}, {b}) = {got}");
                n += 13;
            }
        }
        for i in [0i128, 1, -1, 255, 9007199254740993, -9007199254740995, i64::MAX as i128, u64::MAX as i128] {
            let got = z.f64_of(&from_int(&crate::lit(i)));
            assert!(same(got, i as f64), "{i} as f64 = {got}");
        }
        assert!(n > 8000, "{n}");
    }

    #[test]
    fn recip_positive_matches_division() {
        let Some(mut z) = Solver::new() else {
            eprintln!("skipping: z3 not available (set ZONI_Z3)");
            return;
        };
        let _ = z.0.check();
        let mut vals: Vec<f64> = EDGES.to_vec();
        vals.extend([f64::MAX, -f64::MAX, f64::MIN_POSITIVE, -f64::MIN_POSITIVE, 1e-310, -1e-310, 5.6e-309, 1.7e308]);
        for &a in &vals {
            assert_eq!(z.bool_of(&recip_positive(&lit(a))), 1.0 / a > 0.0, "1 / {a:e} > 0");
            let div = format!("(fp.gt (fp.div RNE {} {}) {})", lit(1.0), lit(a), zero());
            assert_eq!(z.bool_of(&div), 1.0 / a > 0.0, "Z3's 1 / {a:e} > 0");
        }
    }

    /// The floating-point form of `cast_ok` against exact integer range
    /// checks, at every type's boundaries and the doubles around them.
    #[test]
    fn cast_ok_matches_integer_ranges() {
        let Some(mut z) = Solver::new() else {
            eprintln!("skipping: z3 not available (set ZONI_Z3)");
            return;
        };
        let _ = z.0.check();
        let types = [(0i128, 255i128), (-128, 127), (0, 65535), (i32::MIN as i128, i32::MAX as i128), (0, u32::MAX as i128), (i64::MIN as i128, i64::MAX as i128), (0, u64::MAX as i128)];
        let mut vals: Vec<f64> = EDGES.to_vec();
        for &(lo, hi) in &types {
            for b in [lo as f64, hi as f64, (hi + 1) as f64] {
                for v in [b, -b] {
                    vals.extend([v, f64::from_bits(v.to_bits().wrapping_add(1)), f64::from_bits(v.to_bits().wrapping_sub(1)), v + 0.5, v - 0.5, v + 1.0, v - 1.0]);
                }
            }
        }
        let mut n = 0;
        for &a in &vals {
            for &(lo, hi) in &types {
                // Exact: an integral double is an integer that fits in i128 here.
                let ok = a.is_finite() && a.trunc() == a && a.abs() < 1e30 && (a as i128) >= lo && (a as i128) <= hi;
                assert_eq!(z.bool_of(&cast_ok(&lit(a), lo, hi)), ok, "{a:e} ({:#x}) as [{lo}, {hi}]", a.to_bits());
                if ok {
                    let bits = (hi - lo + 1).ilog2();
                    assert_eq!(z.int_of(&cast_value(&lit(a), bits, lo < 0)), a as i128, "value of {a:e} as [{lo}, {hi}]");
                }
                n += 1;
            }
        }
        assert!(n > 1000, "{n}");
    }
}
