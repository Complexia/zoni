//! Contract clauses restated over the types that number lowering chose.
//!
//! Number lowering retypes `f64` locals and returns to `i64` where every
//! value they take is an integer that a double represents exactly (never
//! `-0`, `NaN` or infinite, and within ±2^53). A contract clause over those
//! values can then be restated in integers, and the restatement means the
//! same as the original:
//!
//! * comparisons of integers agree with IEEE comparisons of the same values;
//! * `+`, `-` and `*` agree when the exact result stays within ±2^53, which
//!   is checked here by intervals;
//! * `floor` and `trunc` of an integer are the integer;
//! * a `-0` from `-x` or `x * 0` compares like `0`, and nothing restated
//!   here can tell them apart.
//!
//! Parameters are retyped only by specialization to the module's own calls
//! (an internal function whose callers all pass exact integers in a range).
//! Number lowering states that range as a `requires` of the lowered
//! function, so its lowered contract is explicitly about those calls only
//! (`Contract::specialized`). Within a `requires`, a specialized parameter is
//! restated over that range: for every exact integer argument the stated
//! range admits, the clause means what it means for the same double. In an `ensures` or a loop
//! invariant it is not restated (journal E21): a clause restated there would
//! be proved for the module's integer calls and read as proved for every
//! double the source contract covers.
//!
//! Anything else (division, other conversions, `f64` values that were not
//! retyped, and parameters outside `requires`) has no restatement, and the
//! clause is left out.

use std::collections::{BTreeMap, BTreeSet};

use zoni_core::ir::*;
use zoni_core::{IntTy, Ty};

use crate::numbers::{MAX_EXACT, Range};

const I64: Ty = Ty::Int(IntTy::I64);

/// Lengths are below 2^47 on the x86-64 Linux target (the platform
/// assumption that number lowering also relies on, docs/TRUST.md).
const PLATFORM_MAX_LEN: i128 = (1i128 << 47) - 1;

pub struct Restate<'a> {
    pub f: &'a Function,
    /// Locals retyped from `f64` to `i64`.
    pub retyped: &'a BTreeSet<VarId>,
    /// The return type changed from `f64` (or `Option<f64>`) to `i64`
    /// (`Option<i64>`), with this range.
    pub ret: Option<Range>,
    /// For a `requires` only: specialized parameters with their stated
    /// range (the bounds number lowering states as a `requires`, others
    /// widened to ±2^53). `None` for any other clause.
    pub params: Option<&'a BTreeMap<VarId, Range>>,
}

fn has_f64(t: &Ty) -> bool {
    match t {
        Ty::F64 => true,
        Ty::Option(i) => has_f64(i),
        _ => false,
    }
}

fn mentions_f64(e: &Expr) -> bool {
    let mut any = false;
    walk_expr(e, &mut |x| any |= has_f64(&x.ty));
    any
}

fn exact(r: Range) -> Option<Range> {
    (r.lo >= -MAX_EXACT && r.hi <= MAX_EXACT).then_some(r)
}

impl Restate<'_> {
    /// A boolean clause, or `None` if it has no exact restatement.
    pub fn clause(&self, e: &Expr) -> Option<Expr> {
        if !mentions_f64(e) {
            return Some(e.clone());
        }
        let sp = e.span;
        match &e.kind {
            ExprKind::Lit(_) => Some(e.clone()),
            ExprKind::Unary(UnOp::Not, a) => Some(Expr::new(ExprKind::Unary(UnOp::Not, Box::new(self.clause(a)?)), Ty::Bool, sp)),
            ExprKind::Binary(op, a, b) => match op {
                BinOp::And | BinOp::Or => Some(Expr::binary(*op, self.clause(a)?, self.clause(b)?, Ty::Bool, sp)),
                BinOp::Eq | BinOp::Ne if a.ty == Ty::Bool => Some(Expr::binary(*op, self.clause(a)?, self.clause(b)?, Ty::Bool, sp)),
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge if a.ty == Ty::F64 => {
                    let ((x, _), (y, _)) = (self.int(a)?, self.int(b)?);
                    Some(Expr::binary(*op, x, y, Ty::Bool, sp))
                }
                _ => None,
            },
            ExprKind::Cond(c, a, b) => Some(Expr::new(ExprKind::Cond(Box::new(self.clause(c)?), Box::new(self.clause(a)?), Box::new(self.clause(b)?)), Ty::Bool, sp)),
            ExprKind::Intrinsic(Intrinsic::IsSome, a) => Some(Expr::intrinsic(Intrinsic::IsSome, vec![self.option(&a[0])?], Ty::Bool, sp)),
            _ => None,
        }
    }

    /// An `Option<f64>` value whose payload was retyped.
    fn option(&self, e: &Expr) -> Option<Expr> {
        if !has_f64(&e.ty) {
            return Some(e.clone());
        }
        match &e.kind {
            ExprKind::Result if self.ret.is_some() && e.ty == Ty::option(Ty::F64) => Some(Expr::new(ExprKind::Result, Ty::option(I64), e.span)),
            _ => None,
        }
    }

    /// An `f64` value as an `i64` with its range.
    fn int(&self, e: &Expr) -> Option<(Expr, Range)> {
        let sp = e.span;
        let any = Range { lo: -MAX_EXACT, hi: MAX_EXACT };
        match &e.kind {
            ExprKind::Lit(Lit::F64(v)) => {
                let i = *v as i128;
                (v.fract() == 0.0 && v.is_finite() && (-MAX_EXACT..=MAX_EXACT).contains(&i)).then(|| (Expr::lit_int(i, IntTy::I64, sp), Range::point(i)))
            }
            // A parameter is retyped only when every call in the module
            // passes an integer in a range (specialization). In a `requires`
            // (evaluated on entry) it is restated over that range, which the
            // lowered function also requires. Elsewhere it is not: the clause
            // would hold for the module's calls only (journal E21).
            ExprKind::Var(v) if self.params.and_then(|p| p.get(v)).is_some() => {
                let r = self.params.and_then(|p| p.get(v)).copied()?;
                exact(r).map(|r| (Expr::new(ExprKind::Var(*v), I64, sp), r))
            }
            ExprKind::Var(v) | ExprKind::Old(v) if self.retyped.contains(v) && !self.f.params.contains(v) => {
                let kind = if matches!(e.kind, ExprKind::Var(_)) { ExprKind::Var(*v) } else { ExprKind::Old(*v) };
                Some((Expr::new(kind, I64, sp), any))
            }
            ExprKind::Result if e.ty == Ty::F64 => {
                let r = self.ret?;
                Some((Expr::new(ExprKind::Result, I64, sp), r))
            }
            ExprKind::Intrinsic(Intrinsic::Unwrap, a) => {
                let inner = self.option(&a[0])?;
                let r = if matches!(a[0].kind, ExprKind::Result) { self.ret? } else { any };
                Some((Expr::intrinsic(Intrinsic::Unwrap, vec![inner], I64, sp), r))
            }
            // An integer converted to a double: exact within ±2^53.
            ExprKind::Cast(a) => {
                let Ty::Int(t) = a.ty else { return None };
                let r = match &a.kind {
                    ExprKind::Len(_) => Range { lo: 0, hi: PLATFORM_MAX_LEN },
                    _ => exact(Range { lo: t.min_value(), hi: t.max_value() })?,
                };
                if mentions_f64(a) {
                    return None;
                }
                let x = if t == IntTy::I64 { (**a).clone() } else { Expr::cast((**a).clone(), I64, sp) };
                Some((x, r))
            }
            ExprKind::Intrinsic(Intrinsic::F64Floor | Intrinsic::F64Trunc, a) => self.int(&a[0]),
            ExprKind::Unary(UnOp::Neg, a) => {
                let (x, r) = self.int(a)?;
                Some((Expr::new(ExprKind::Unary(UnOp::Neg, Box::new(x)), I64, sp), Range { lo: -r.hi, hi: -r.lo }))
            }
            ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), a, b) => {
                let ((x, rx), (y, ry)) = (self.int(a)?, self.int(b)?);
                let r = match op {
                    BinOp::Add => Range { lo: rx.lo + ry.lo, hi: rx.hi + ry.hi },
                    BinOp::Sub => Range { lo: rx.lo - ry.hi, hi: rx.hi - ry.lo },
                    _ => {
                        let c = [rx.lo * ry.lo, rx.lo * ry.hi, rx.hi * ry.lo, rx.hi * ry.hi];
                        Range { lo: *c.iter().min().unwrap(), hi: *c.iter().max().unwrap() }
                    }
                };
                Some((Expr::binary(*op, x, y, I64, sp), exact(r)?))
            }
            _ => None,
        }
    }
}
