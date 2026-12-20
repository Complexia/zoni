//! Comparisons of an integer quotient with a double constant, as exact
//! integer comparisons.
//!
//! For integers `n` and `d` with known ranges (`d` never zero, never `-0`),
//! JavaScript evaluates `n / d > c` by rounding the exact quotient to the
//! nearest double, then comparing. IEEE division is correctly rounded and
//! rounding is monotone, so the set of exact quotients `q` with
//! `round(q) > c` is an up-set of the rationals: `q > m` or `q >= m` for the
//! midpoint `m` between `c` and the next double above it (which side the
//! midpoint itself takes is decided by round-half-to-even). The comparison
//! is therefore an exact rational comparison, `n * 2^k > p * d`.
//!
//! The constants of that comparison are large. Over a bounded domain far
//! fewer fractions occur, so any threshold `r` between the largest quotient
//! of the domain outside the set (`x1`) and the smallest inside (`x2`) gives
//! the same answer on every input: `q > r` for `x1 <= r < x2`. We take the
//! simplest such fraction `a / b` (smallest denominator, via the
//! Stern-Brocot tree), so `suspicious / limit > 0.12` with
//! `limit <= 4096` becomes `25 * suspicious > 3 * limit`.
//!
//! Nothing here depends on particular constants: the result is derived from
//! the double `c`, the operator and the ranges, and `x1 <= r < x2` is checked
//! directly before it is returned.

use crate::numbers::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    /// `x OP y` written as `y OP' x`.
    pub fn flip(self) -> Cmp {
        match self {
            Cmp::Lt => Cmp::Gt,
            Cmp::Le => Cmp::Ge,
            Cmp::Gt => Cmp::Lt,
            Cmp::Ge => Cmp::Le,
        }
    }
}

/// A rational `num / den` with `den > 0`.
#[derive(Clone, Copy, Debug)]
struct Frac {
    num: i128,
    den: i128,
}

impl Frac {
    fn new(num: i128, den: i128) -> Frac {
        if den < 0 { Frac { num: -num, den: -den } } else { Frac { num, den } }
    }
    fn int(n: i128) -> Frac {
        Frac { num: n, den: 1 }
    }
    /// `self < o`, or `None` if the cross products overflow.
    fn cmp(self, o: Frac) -> Option<std::cmp::Ordering> {
        Some(self.num.checked_mul(o.den)?.cmp(&o.num.checked_mul(self.den)?))
    }
    fn lt(self, o: Frac) -> Option<bool> {
        Some(self.cmp(o)? == std::cmp::Ordering::Less)
    }
    fn le(self, o: Frac) -> Option<bool> {
        Some(self.cmp(o)? != std::cmp::Ordering::Greater)
    }
    fn floor(self) -> i128 {
        self.num.div_euclid(self.den)
    }
    fn is_int(self) -> bool {
        self.num.rem_euclid(self.den) == 0
    }
    fn sub_int(self, n: i128) -> Option<Frac> {
        Some(Frac { num: self.num.checked_sub(n.checked_mul(self.den)?)?, den: self.den })
    }
    fn recip(self) -> Frac {
        Frac::new(self.den, self.num)
    }
}

/// A finite double as an exact fraction `num / 2^k`, if it fits.
fn exact(c: f64) -> Option<Frac> {
    if !c.is_finite() {
        return None;
    }
    if c == 0.0 {
        return Some(Frac::int(0));
    }
    let bits = c.to_bits();
    let sign = if bits >> 63 == 1 { -1 } else { 1 };
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = (bits & ((1u64 << 52) - 1)) as i128;
    let (m, e) = if exp == 0 { (frac, -1074) } else { (frac | (1 << 52), exp - 1075) };
    if e >= 0 {
        if e > 60 {
            return None;
        }
        Some(Frac::int(sign * (m << e)))
    } else {
        if -e > 100 {
            return None;
        }
        Some(Frac::new(sign * m, 1i128 << (-e)))
    }
}

/// The next double above `c`.
fn next_up(c: f64) -> f64 {
    if c == 0.0 {
        return f64::from_bits(1);
    }
    let b = c.to_bits();
    if c > 0.0 { f64::from_bits(b + 1) } else { f64::from_bits(b - 1) }
}

/// The next double below `c`.
fn next_down(c: f64) -> f64 {
    -next_up(-c)
}

/// The set `{q : round(q) > c}` as `q > m` (`strict`) or `q >= m`.
///
/// Valid for quotients of the domains `quotient_vs_const` accepts, which are
/// 0 or at least 2^-22 in magnitude: near zero only the sign matters.
fn above(c: f64) -> Option<(Frac, bool)> {
    if c.abs() < 1e-300 {
        // round(q) > c iff q > 0 (c >= 0, including -0) or q >= 0 (c < 0).
        return Some((Frac::int(0), c >= 0.0));
    }
    let u = next_up(c);
    if !u.is_finite() || !c.is_normal() || !u.is_normal() {
        return None;
    }
    let (fc, fu) = (exact(c)?, exact(u)?);
    // The midpoint (c + u) / 2, over a common power-of-two denominator.
    let den = fc.den.max(fu.den);
    let num = fc.num.checked_mul(den / fc.den)?.checked_add(fu.num.checked_mul(den / fu.den)?)?;
    let mid = Frac::new(num, den.checked_mul(2)?);
    // Round half to even: the midpoint goes to whichever has an even
    // significand, which is the one whose bit pattern is even.
    let mid_rounds_up = u.to_bits() & 1 == 0;
    Some((mid, !mid_rounds_up))
}

/// The simplest fraction `p / q` (smallest `q`) with `lo <= p/q < hi`.
fn simplest(lo: Frac, hi: Frac) -> Option<Frac> {
    simplest_in(lo, true, Some(hi), false, 0)
}

/// The simplest fraction in the interval from `lo` to `hi` (`None` is
/// infinity), with the given inclusivity. Requires `lo < hi`.
fn simplest_in(lo: Frac, lo_incl: bool, hi: Option<Frac>, hi_incl: bool, depth: u32) -> Option<Frac> {
    if depth > 200 {
        return None;
    }
    let inside_hi = |x: Frac| -> Option<bool> {
        match hi {
            None => Some(true),
            Some(h) => Some(if hi_incl { x.le(h)? } else { x.lt(h)? }),
        }
    };
    // Negative intervals: mirror.
    if let Some(h) = hi {
        if h.le(Frac::int(0))? && !(h.num == 0 && hi_incl) {
            let r = simplest_in(Frac::new(-h.num, h.den), hi_incl, Some(Frac::new(-lo.num, lo.den)), lo_incl, depth + 1)?;
            return Some(Frac::new(-r.num, r.den));
        }
    }
    let zero = Frac::int(0);
    if (if lo_incl { lo.le(zero)? } else { lo.lt(zero)? }) && inside_hi(zero)? {
        return Some(zero);
    }
    // Now lo >= 0. The smallest integer in the interval, if any.
    let n = lo.floor();
    let first = if lo.is_int() && lo_incl { n } else { n + 1 };
    if inside_hi(Frac::int(first))? {
        return Some(Frac::int(first));
    }
    // The interval lies strictly between n and n + 1: n + 1/x with x in
    // (1/(hi - n), 1/(lo - n)).
    let h = hi?;
    let new_lo = h.sub_int(n)?.recip();
    let lo_rest = lo.sub_int(n)?;
    let new_hi = if lo_rest.num == 0 { None } else { Some(lo_rest.recip()) };
    let x = simplest_in(new_lo, hi_incl, new_hi, lo_incl, depth + 1)?;
    // n + 1/x = (n * x.num + x.den) / x.num
    Some(Frac::new(n.checked_mul(x.num)?.checked_add(x.den)?, x.num))
}

/// An exact integer form of `n / d OP c` for `n` in `nr` and `d` in `dr`
/// (`dr` must not contain 0): `(a, b, op2)` meaning `n * b OP2 a * d` when
/// `d > 0` (callers flip signs for negative `d`). `None` when the domain is
/// too large to search or the constants would not fit.
pub fn quotient_vs_const(nr: Range, dr: Range, op: Cmp, c: f64) -> Option<(i128, i128, Cmp)> {
    if dr.lo < 1 || dr.hi - dr.lo > (1 << 22) {
        return None;
    }
    // Reduce every operator to the up-set `round(q) > t`.
    let (t, negate) = match op {
        Cmp::Gt => (c, false),
        Cmp::Ge => (next_down(c), false),
        Cmp::Le => (c, true),
        Cmp::Lt => (next_down(c), true),
    };
    let (mid, strict) = above(t)?;
    // Over the domain: the largest quotient outside the set and the
    // smallest inside.
    let mut x1: Option<Frac> = None;
    let mut x2: Option<Frac> = None;
    for d in dr.lo..=dr.hi {
        // mid * d as a fraction, then the integer threshold for n.
        let md = Frac::new(mid.num.checked_mul(d)?, mid.den);
        let (largest_out, smallest_in) = if strict {
            (md.floor(), md.floor() + 1)
        } else if md.is_int() {
            (md.floor() - 1, md.floor())
        } else {
            (md.floor(), md.floor() + 1)
        };
        let out_n = largest_out.min(nr.hi);
        if out_n >= nr.lo {
            let q = Frac::new(out_n, d);
            x1 = Some(match x1 {
                Some(x) if !x.lt(q)? => x,
                _ => q,
            });
        }
        let in_n = smallest_in.max(nr.lo);
        if in_n <= nr.hi {
            let q = Frac::new(in_n, d);
            x2 = Some(match x2 {
                Some(x) if !q.lt(x)? => x,
                _ => q,
            });
        }
    }
    let (x1, x2) = (x1?, x2?);
    // Two cuts separate the domain's quotients: `q > r` for `x1 <= r < x2`
    // and `q >= r` for `x1 < r <= x2`. Take the simpler fraction.
    let strict_cut = simplest(x1, x2).filter(|r| x1.le(*r) == Some(true) && r.lt(x2) == Some(true));
    let closed_cut = simplest_in(x1, false, Some(x2), true, 0).filter(|r| x1.lt(*r) == Some(true) && r.le(x2) == Some(true));
    let simpler = |a: &Frac, b: &Frac| (a.den, a.num.abs()) <= (b.den, b.num.abs());
    let (r, closed) = match (strict_cut, closed_cut) {
        (Some(a), Some(b)) if simpler(&a, &b) => (a, false),
        (_, Some(b)) => (b, true),
        (Some(a), None) => (a, false),
        (None, None) => return None,
    };
    // q in the set iff q > r (or q >= r), i.e. n * r.den > r.num * d for
    // d > 0; the complement for the negated operators.
    let op2 = match (negate, closed) {
        (false, false) => Cmp::Gt,
        (false, true) => Cmp::Ge,
        (true, false) => Cmp::Le,
        (true, true) => Cmp::Lt,
    };
    Some((r.num, r.den, op2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(op: Cmp, x: f64, c: f64) -> bool {
        match op {
            Cmp::Lt => x < c,
            Cmp::Le => x <= c,
            Cmp::Gt => x > c,
            Cmp::Ge => x >= c,
        }
    }

    fn int_holds(op: Cmp, l: i128, r: i128) -> bool {
        match op {
            Cmp::Lt => l < r,
            Cmp::Le => l <= r,
            Cmp::Gt => l > r,
            Cmp::Ge => l >= r,
        }
    }

    /// Every (n, d) of the domain agrees with IEEE division and comparison.
    fn check(nr: Range, dr: Range, op: Cmp, c: f64) -> Option<(i128, i128, Cmp)> {
        let res = quotient_vs_const(nr, dr, op, c);
        if let Some((a, b, op2)) = res {
            for d in dr.lo..=dr.hi {
                for n in nr.lo..=nr.hi {
                    let want = holds(op, n as f64 / d as f64, c);
                    let got = int_holds(op2, n * b, a * d);
                    assert_eq!(want, got, "n={n} d={d} op={op:?} c={c} -> {a}/{b} {op2:?}");
                }
            }
        }
        res
    }

    #[test]
    fn binary_sniffing_threshold() {
        // `s / l > 0.12` for 0 <= s <= l <= 4096: 25 s > 3 l.
        let r = check(Range { lo: 0, hi: 4096 }, Range { lo: 1, hi: 4096 }, Cmp::Gt, 0.12);
        assert_eq!(r, Some((3, 25, Cmp::Gt)));
    }

    /// The whole domain of the binary-sniffing heuristic: every count
    /// `0 <= s <= l` for `1 <= l <= 4096` (8,394,752 pairs).
    #[test]
    fn binary_sniffing_whole_domain() {
        let (a, b, op2) = quotient_vs_const(Range { lo: 0, hi: 4096 }, Range { lo: 1, hi: 4096 }, Cmp::Gt, 0.12).unwrap();
        let mut pairs = 0u64;
        for l in 1..=4096i128 {
            for s in 0..=l {
                pairs += 1;
                assert_eq!(s as f64 / l as f64 > 0.12, int_holds(op2, s * b, a * l), "s={s} l={l}");
            }
        }
        assert_eq!(pairs, 8_394_752);
    }

    #[test]
    fn exhaustive_small_domains() {
        let consts = [0.12, 0.3, 0.5, 1.0 / 3.0, 2.0 / 3.0, 0.1, 0.7, 1.0, 1.5, -0.25, -0.3, 0.0, 7.25, 0.999999, 1e-3, 100.5];
        for &c in &consts {
            for op in [Cmp::Lt, Cmp::Le, Cmp::Gt, Cmp::Ge] {
                for (nr, dr) in [
                    (Range { lo: 0, hi: 300 }, Range { lo: 1, hi: 300 }),
                    (Range { lo: -200, hi: 200 }, Range { lo: 1, hi: 97 }),
                    (Range { lo: 5, hi: 5 }, Range { lo: 1, hi: 1000 }),
                    (Range { lo: -1000, hi: 1000 }, Range { lo: 1, hi: 1 }),
                ] {
                    check(nr, dr, op, c);
                }
            }
        }
    }

    #[test]
    fn exact_threshold_ties() {
        // A constant that is itself a domain quotient (1/2, 3/4): the tie must
        // follow the operator.
        for &c in &[0.5, 0.75, 0.25, 2.0] {
            for op in [Cmp::Lt, Cmp::Le, Cmp::Gt, Cmp::Ge] {
                assert!(check(Range { lo: 0, hi: 64 }, Range { lo: 1, hi: 64 }, op, c).is_some());
            }
        }
    }

    #[test]
    fn integer_bound_with_fraction() {
        // d = 1: `x > 0.5` is `x > 0`, `x <= 2.5` is `x <= 2`.
        assert_eq!(check(Range { lo: -10, hi: 10 }, Range { lo: 1, hi: 1 }, Cmp::Gt, 0.5), Some((0, 1, Cmp::Gt)));
        let (a, b, op) = check(Range { lo: -10, hi: 10 }, Range { lo: 1, hi: 1 }, Cmp::Le, 2.5).unwrap();
        assert_eq!((a, b, op), (2, 1, Cmp::Le));
    }

    /// The public fixture's domain (examples/binary/sniff.ts): every
    /// `0 <= c <= n` for `1 <= n <= 8000`, against `c / n > 0.3`.
    #[test]
    fn sniff_fixture_whole_domain() {
        let (a, b, op2) = quotient_vs_const(Range { lo: 0, hi: 8000 }, Range { lo: 1, hi: 8000 }, Cmp::Gt, 0.3).unwrap();
        assert_eq!((a, b, op2), (3, 10, Cmp::Gt));
        for n in 1..=8000i128 {
            for c in 0..=n {
                assert_eq!(c as f64 / n as f64 > 0.3, int_holds(op2, c * b, a * n), "c={c} n={n}");
            }
        }
    }

    #[test]
    fn closed_cut_when_simpler() {
        // `h / n >= 0.75` with n up to 10^6: the strict cut would need the
        // largest quotient below 3/4 (749999/999999); `4h >= 3n` is exact.
        let (nr, dr) = (Range { lo: 0, hi: 1_000_000 }, Range { lo: 1, hi: 1_000_000 });
        assert_eq!(quotient_vs_const(nr, dr, Cmp::Ge, 0.75), Some((3, 4, Cmp::Ge)));
        assert_eq!(quotient_vs_const(nr, dr, Cmp::Lt, 0.75), Some((3, 4, Cmp::Lt)));
        // Exhaustively on a smaller copy of the domain.
        assert_eq!(check(Range { lo: 0, hi: 2000 }, Range { lo: 1, hi: 2000 }, Cmp::Ge, 0.75), Some((3, 4, Cmp::Ge)));
        assert_eq!(check(Range { lo: 0, hi: 2000 }, Range { lo: 1, hi: 2000 }, Cmp::Lt, 0.75), Some((3, 4, Cmp::Lt)));
        // And on the boundary of the full domain, for every d.
        for d in 1..=1_000_000i128 {
            let k = 3 * d / 4;
            for h in [k.saturating_sub(1), k, k + 1, k + 2] {
                assert_eq!(h as f64 / d as f64 >= 0.75, 4 * h >= 3 * d, "h={h} d={d}");
            }
        }
    }

    #[test]
    fn large_domain_random_samples() {
        // Domain too big to enumerate n fully: sample, with a seeded LCG.
        let mut s: u64 = 0x9e3779b97f4a7c15;
        let mut next = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            s >> 11
        };
        for &c in &[0.12, 0.3, 1.0 / 7.0, 0.618] {
            let nr = Range { lo: 0, hi: 1 << 30 };
            let dr = Range { lo: 1, hi: 1 << 16 };
            let (a, b, op2) = quotient_vs_const(nr, dr, Cmp::Gt, c).unwrap();
            for _ in 0..200_000 {
                let d = 1 + (next() % (1 << 16)) as i128;
                let n = (next() % (1 << 30)) as i128;
                assert_eq!((n as f64 / d as f64) > c, int_holds(op2, n * b, a * d), "n={n} d={d} c={c}");
                // Also right at the boundary for this d.
                let k = (a * d) / b;
                for n in [k - 1, k, k + 1].into_iter().filter(|n| *n >= 0) {
                    assert_eq!((n as f64 / d as f64) > c, int_holds(op2, n * b, a * d), "edge n={n} d={d} c={c}");
                }
            }
        }
    }
}
