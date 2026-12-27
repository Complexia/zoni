//! Number lowering: replace IEEE `f64` arithmetic with exact integer
//! arithmetic where an interval analysis proves the two agree.
//!
//! TypeScript's `number` is a double. Native code is faster on integers, but
//! the substitution is only sound when every intermediate value is an
//! integer that the double represents exactly, and no operation can produce
//! `-0` or `NaN`. This pass establishes those facts with a flow-sensitive
//! interval analysis over Core:
//!
//! * a value has an *integer form* with range `[lo, hi]` if it is an integer
//!   (never `-0`, `NaN` or infinite) within that range and `|lo|, |hi| <= 2^53`;
//! * `+`, `-` and `*` of integer forms are exact when the result range stays
//!   within `±2^53` (and, for `*`, cannot produce `-0`);
//! * guards such as `bytes.length < 4` and `i < bytes.length` refine ranges,
//!   so element reads that are provably in bounds become plain indexing;
//! * loops are analyzed to a fixpoint with widening.
//!
//! Locals and return values whose every definition has an integer form are
//! retyped from `f64` to `i64`. The pass never changes observable behavior:
//! differential tests compare the lowered and original Core in the reference
//! interpreter (see `tests/`), and the Rattle backend re-proves every bound
//! the lowered code relies on.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use zoni_core::ir::*;
use zoni_core::{IntTy, Span, Ty};

pub const MAX_EXACT: i128 = 1 << 53;
const THRESHOLDS: &[i128] = &[
    -MAX_EXACT,
    -(1 << 31),
    -1,
    0,
    255,
    65535,
    (1 << 31) - 1,
    (1 << 32) - 1,
    MAX_EXACT - 1,
    MAX_EXACT,
];

/// Typed arrays hold at most 2^53 - 1 elements (the Core slice invariant).
const MAX_LEN: i128 = MAX_EXACT - 1;

/// On the x86-64 Linux target, user space is 47 bits, so a byte buffer
/// holds fewer than 2^47 elements. Sums of a few lengths and indices then
/// stay far below 2^53, where doubles are exact. This is a platform
/// assumption (docs/TRUST.md), used only for slice lengths.
const PLATFORM_MAX_LEN: i128 = (1i128 << 47) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub lo: i128,
    pub hi: i128,
}

impl Range {
    pub fn point(v: i128) -> Range {
        Range { lo: v, hi: v }
    }
    fn hull(self, o: Range) -> Range {
        Range { lo: self.lo.min(o.lo), hi: self.hi.max(o.hi) }
    }
    fn exact(self) -> Option<Range> {
        (self.lo >= -MAX_EXACT && self.hi <= MAX_EXACT && self.lo <= self.hi).then_some(self)
    }
    fn contains(self, v: i128) -> bool {
        self.lo <= v && v <= self.hi
    }
    fn within(self, t: IntTy) -> bool {
        self.lo >= t.min_value() && self.hi <= t.max_value()
    }
    fn of_ty(t: IntTy) -> Range {
        Range { lo: t.min_value(), hi: t.max_value() }
    }
}

/// What the pass learned, for evidence reports.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub functions: Vec<FunctionReport>,
}

#[derive(Clone, Debug, Default)]
pub struct FunctionReport {
    pub name: String,
    /// Locals retyped from f64 to i64, with their proven ranges.
    pub retyped_locals: Vec<(String, Range)>,
    /// The proven range of the (possibly optional) integer return value.
    pub return_range: Option<Range>,
    /// Element reads proven in bounds.
    pub bounds_proved: u32,
    /// Element reads that keep their run-time check.
    pub bounds_checked: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Env {
    reachable: bool,
    ranges: BTreeMap<VarId, Range>,
    min_len: BTreeMap<VarId, i128>,
    /// `(i, s)`: the value of local `i` is below `len(s)`.
    lt_len: BTreeSet<(VarId, VarId)>,
    /// Difference constraints `a - b <= k` between integer-valued locals and
    /// slice lengths, kept closed (every implied constraint is present).
    diff: BTreeMap<(Node, Node), i128>,
    /// `Option` locals that hold `Some`.
    some: BTreeSet<VarId>,
}

/// A quantity in a difference constraint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    /// The value of an integer-valued local.
    V(VarId),
    /// The length of a slice local.
    Len(VarId),
}

/// Constraints over more quantities than this are not closed (closure is
/// cubic); they are dropped instead, which only loses precision.
const MAX_DIFF_NODES: usize = 64;

impl Env {
    fn start() -> Env {
        Env { reachable: true, ..Default::default() }
    }
    fn dead() -> Env {
        Env::default()
    }
    fn join(&self, o: &Env) -> Env {
        if !self.reachable {
            return o.clone();
        }
        if !o.reachable {
            return self.clone();
        }
        let ranges = self
            .ranges
            .iter()
            .filter_map(|(k, r)| o.ranges.get(k).map(|r2| (*k, r.hull(*r2))))
            .collect();
        let min_len = self.min_len.iter().filter_map(|(k, a)| o.min_len.get(k).map(|b| (*k, (*a).min(*b)))).collect();
        let lt_len = self.lt_len.intersection(&o.lt_len).cloned().collect();
        let diff = self.diff.iter().filter_map(|(k, a)| o.diff.get(k).map(|b| (*k, (*a).max(*b)))).collect();
        let some = self.some.intersection(&o.some).cloned().collect();
        Env { reachable: true, ranges, min_len, lt_len, diff, some }
    }
    /// Widen `self` (the previous loop head) with `next`: any bound that grew
    /// jumps to the edge of the exact range.
    fn widen(&self, next: &Env) -> Env {
        let j = self.join(next);
        if !self.reachable {
            return j;
        }
        let mut out = j.clone();
        for (k, r) in j.ranges.iter() {
            if let Some(old) = self.ranges.get(k) {
                // Widen to the next threshold, so common machine ranges
                // (bytes, 32-bit words) survive loops.
                // Past the last threshold there is no bound: the range is
                // dropped (an integer local falls back to its type, an f64
                // one loses its integer form). Clamping it to 2^53 would
                // claim a bound the value can exceed (a `u64` sum).
                let lo = if r.lo < old.lo { THRESHOLDS.iter().rev().find(|&&t| t <= r.lo).copied() } else { Some(r.lo) };
                let hi = if r.hi > old.hi { THRESHOLDS.iter().find(|&&t| t >= r.hi).copied() } else { Some(r.hi) };
                match (lo, hi) {
                    (Some(lo), Some(hi)) => {
                        out.ranges.insert(*k, Range { lo, hi });
                    }
                    _ => {
                        out.ranges.remove(k);
                    }
                }
            }
        }
        // A difference constraint that weakened is dropped.
        out.diff = j.diff.iter().filter(|(k, b)| self.diff.get(k).is_some_and(|a| *b <= a)).map(|(k, b)| (*k, *b)).collect();
        out.tighten();
        out
    }
    fn kill(&mut self, v: VarId) {
        self.ranges.remove(&v);
        self.min_len.remove(&v);
        self.lt_len.retain(|(i, s)| *i != v && *s != v);
        self.diff.retain(|(a, b), _| !matches!(a, Node::V(x) | Node::Len(x) if *x == v) && !matches!(b, Node::V(x) | Node::Len(x) if *x == v));
        self.some.remove(&v);
    }

    /// The constraint `a - b <= k`, as it stands.
    fn diff_bound(&self, a: Node, b: Node) -> Option<i128> {
        if a == b { Some(0) } else { self.diff.get(&(a, b)).copied() }
    }

    /// Add `a - b <= k` and everything it implies (incremental closure).
    /// A contradiction makes the environment unreachable.
    fn add_diff(&mut self, a: Node, b: Node, k: i128) {
        if !self.reachable || a == b {
            if a == b && k < 0 {
                *self = Env::dead();
            }
            return;
        }
        if self.diff_bound(a, b).is_some_and(|old| old <= k) {
            return;
        }
        // z - a <= dz and b - w <= dw give z - w <= dz + k + dw.
        let mut into_a: Vec<(Node, i128)> = vec![(a, 0)];
        let mut from_b: Vec<(Node, i128)> = vec![(b, 0)];
        for (&(x, y), &d) in &self.diff {
            if y == a {
                into_a.push((x, d));
            }
            if x == b {
                from_b.push((y, d));
            }
        }
        let mut nodes: BTreeSet<Node> = self.diff.keys().flat_map(|(x, y)| [*x, *y]).collect();
        nodes.insert(a);
        nodes.insert(b);
        if nodes.len() > MAX_DIFF_NODES {
            return;
        }
        for &(z, dz) in &into_a {
            for &(w, dw) in &from_b {
                let bound = dz + k + dw;
                if z == w {
                    if bound < 0 {
                        *self = Env::dead();
                        return;
                    }
                    continue;
                }
                let e = self.diff.entry((z, w)).or_insert(bound);
                *e = (*e).min(bound);
            }
        }
    }

    /// After `x = x + c`: every constraint on `x` moves by `c`.
    fn shift(&mut self, x: VarId, c: i128) {
        let xn = Node::V(x);
        let moved: BTreeMap<(Node, Node), i128> = self
            .diff
            .iter()
            .map(|(&(a, b), &k)| ((a, b), if a == xn { k + c } else if b == xn { k - c } else { k }))
            .collect();
        self.diff = moved;
    }

    /// Narrow ranges with the difference constraints.
    fn tighten(&mut self) {
        if !self.reachable {
            return;
        }
        for (&(a, b), &k) in &self.diff.clone() {
            match (a, b) {
                (Node::V(x), Node::V(y)) => {
                    let (Some(rx), Some(ry)) = (self.ranges.get(&x).copied(), self.ranges.get(&y).copied()) else { continue };
                    let nx = Range { lo: rx.lo, hi: rx.hi.min(ry.hi + k) };
                    let ny = Range { lo: ry.lo.max(rx.lo - k), hi: ry.hi };
                    self.ranges.insert(x, nx);
                    self.ranges.insert(y, ny);
                }
                // x - len(s) <= k: len(s) >= x - k.
                (Node::V(x), Node::Len(sl)) => {
                    if let Some(rx) = self.ranges.get(&x).copied() {
                        let n = (rx.lo - k).max(0);
                        let cur = self.min_len.get(&sl).copied().unwrap_or(0);
                        if n > cur {
                            self.min_len.insert(sl, n.min(MAX_LEN + 1));
                        }
                    }
                }
                // len(s) - x <= k: x >= len(s) - k >= min_len(s) - k.
                (Node::Len(sl), Node::V(x)) => {
                    if let Some(rx) = self.ranges.get(&x).copied() {
                        let lo = self.min_len.get(&sl).copied().unwrap_or(0) - k;
                        self.ranges.insert(x, Range { lo: rx.lo.max(lo), hi: rx.hi });
                    }
                }
                _ => {}
            }
        }
        if self.ranges.values().any(|r| r.lo > r.hi) || self.min_len.values().any(|&n| n > MAX_LEN) {
            *self = Env::dead();
        }
    }
}

/// A rewritten f64-typed expression.
enum Num {
    /// An `i64` expression whose value, as a double, equals the original.
    Int(Expr, Range),
    /// The original f64 computation (rewritten inside).
    Float(Expr),
}

/// A rewritten `Option<f64>`-typed expression.
enum OptNum {
    Int(Expr, Range),
    Float(Expr),
}

const I64: Ty = Ty::Int(IntTy::I64);

fn opt_i64() -> Ty {
    Ty::option(I64)
}

fn int_lit(v: i128, t: IntTy, span: Span) -> Expr {
    Expr::lit_int(v, t, span)
}

/// Facts about f64 parameters of internal functions: `Some(range)` when
/// every call site passes an exact integer in `range`.
type ParamFacts = HashMap<FnId, Vec<Option<Range>>>;

/// Observed argument ranges: `(callee, param index, range if exact integer)`.
type Observations = Vec<(FnId, usize, Option<Range>)>;

/// Run the pass over a module.
///
/// Internal (non-exported) functions are specialized: an `f64` parameter
/// becomes `i64` when every call site passes an exact integer. Exported
/// functions that are also called internally get an internal clone
/// (`name.internal`) that the internal call sites use, so the exported
/// entry keeps full JavaScript number semantics. Specialization is
/// iterated until every call site passes what was assumed (a
/// post-fixpoint, see `lower_fixpoint`); if that does not happen within a
/// few rounds, nothing is specialized. Each specialized parameter's range
/// is then stated as a `requires` of its function (`state_param_facts`).
pub fn lower_numbers(m: &Module) -> (Module, Report) {
    let m = &without_measures(m);
    let internal = clone_internal_entries(m);
    let (guarded, gids) = guard_exported_entries(&internal);
    let (mut out, report, facts) = lower_fixpoint(&guarded, &gids);
    // A guarded clone none of whose parameters could be specialized, or
    // whose lowered code is the entry's own, only costs the guard: lower
    // without it.
    let useful = |g: FnId, entry: FnId| {
        facts.get(&g).is_some_and(|v| v.iter().any(|x| x.is_some()))
            && format!("{:?}", out.functions[g as usize].body) != format!("{:?}", &out.functions[entry as usize].body[1..])
    };
    if gids.iter().any(|&(g, e)| !useful(g, e)) {
        let keep: BTreeSet<FnId> = gids.iter().filter(|&&(g, e)| useful(g, e)).map(|(_, f)| *f).collect();
        let (guarded, gids) = guard_exported_entries_only(&internal, &keep);
        let (mut out, report, facts) = lower_fixpoint(&guarded, &gids);
        state_param_facts(&mut out, &facts, &gids);
        state_guard_ranges(&mut out, &gids);
        return (out, report);
    }
    state_param_facts(&mut out, &facts, &gids);
    state_guard_ranges(&mut out, &gids);
    (out, report)
}

/// `m` without termination measures, on functions and loops. Termination
/// is proved on the source's Core (journal E29). A measure over lowered
/// types would need its own restatement, and a `number` measure kept on a
/// function whose parameters become `i64` would no longer be well-typed
/// Core. Clones and guarded copies are made from this module, so none of
/// them carries one either. `decreases_stated` is kept: it describes the
/// source.
fn without_measures(m: &Module) -> Module {
    fn strip(b: &mut Block) {
        for s in b {
            match &mut s.kind {
                StmtKind::While { body, step, dec, .. } => {
                    dec.clear();
                    strip(body);
                    strip(step);
                }
                StmtKind::If { then_, else_, .. } => {
                    strip(then_);
                    strip(else_);
                }
                _ => {}
            }
        }
    }
    let mut out = m.clone();
    for f in &mut out.functions {
        f.contract.decreases.clear();
        strip(&mut f.body);
    }
    out
}

/// The bounds of a specialized parameter's range that are stated as a
/// `requires` (`state_param_facts`): every bound except those near or past
/// the platform's length limit. Those come from lowering's platform
/// assumption, which a prover does not share (Z3 and Rattle allow slices up
/// to 2^53 − 1 elements), so a caller passing `i + 1` for `i < len` could
/// not prove them. Leaving a bound out only weakens the `requires`.
fn stated_bounds(r: Range) -> (Option<i128>, Option<i128>) {
    let near_limit = |b: i128| b.abs() >= PLATFORM_MAX_LEN / 2;
    ((!near_limit(r.lo)).then_some(r.lo), (!near_limit(r.hi)).then_some(r.hi))
}

/// Give each specialized internal function a `requires` for the range of
/// each specialized parameter (its stated bounds), ahead of its restated
/// source `requires`. The lowered code is equivalent to the source only for
/// such arguments, and every call in the module passes one (the
/// post-fixpoint, `lower_fixpoint`). Stating it lets a proof of the lowered
/// function assume it, and makes every caller's proof check it at each
/// call, as for guarded clones (journal E26). The lowered contract is then
/// explicitly about the module's own calls (`Contract::specialized`).
fn state_param_facts(m: &mut Module, facts: &ParamFacts, gids: &[(FnId, FnId)]) {
    for (&fid, rs) in facts {
        if gids.iter().any(|&(g, _)| g == fid) {
            continue;
        }
        let f = &mut m.functions[fid as usize];
        let span = f.span;
        let mut clauses = vec![];
        for (k, r) in rs.iter().enumerate() {
            let Some(r) = *r else { continue };
            let p = f.params[k];
            if f.locals[p as usize].ty != I64 {
                continue;
            }
            let x = || Expr::var(p, I64, span);
            let (lo, hi) = stated_bounds(r);
            let ge = lo.map(|lo| Expr::binary(BinOp::Le, int_lit(lo, IntTy::I64, span), x(), Ty::Bool, span));
            let le = hi.map(|hi| Expr::binary(BinOp::Le, x(), int_lit(hi, IntTy::I64, span), Ty::Bool, span));
            clauses.extend(match (ge, le) {
                (Some(a), Some(b)) => Some(Expr::binary(BinOp::And, a, b, Ty::Bool, span)),
                (a, b) => a.or(b),
            });
        }
        f.contract.specialized += clauses.len();
        clauses.append(&mut f.contract.requires);
        f.contract.requires = clauses;
    }
}

/// Give each guarded clone a `requires` for the range its guard
/// establishes, over the clone's lowered parameter types, so a proof of the
/// clone covers exactly the calls the guard lets through (and Z3 checks it
/// at the one call, in the entry). Added after lowering: the `requires` is
/// about the clone, not a restatement of the source contract, which covers
/// every double.
fn state_guard_ranges(m: &mut Module, gids: &[(FnId, FnId)]) {
    for &(g, entry) in gids {
        // The guard covers the entry's `f64` parameters only.
        let guarded: Vec<bool> = m.functions[entry as usize].param_tys().iter().map(|t| *t == Ty::F64).collect();
        let f = &mut m.functions[g as usize];
        let span = f.span;
        for k in (0..f.params.len()).filter(|&k| guarded[k]) {
            let p = f.params[k];
            let ty = f.locals[p as usize].ty.clone();
            let bound = |v: i128| match ty {
                Ty::F64 => Some(Expr::new(ExprKind::Lit(Lit::F64(v as f64)), Ty::F64, span)),
                Ty::Int(it) => Some(Expr::lit_int(v, it, span)),
                _ => None,
            };
            let (Some(lo), Some(hi)) = (bound(GUARD_RANGE.lo), bound(GUARD_RANGE.hi)) else { continue };
            let x = || Expr::var(p, ty.clone(), span);
            let ge = Expr::binary(BinOp::Ge, x(), lo, Ty::Bool, span);
            let le = Expr::binary(BinOp::Le, x(), hi, Ty::Bool, span);
            f.contract.requires.push(Expr::binary(BinOp::And, ge, le, Ty::Bool, span));
        }
    }
}

/// The range of integers a guarded entry passes to its integer clone.
const GUARD_RANGE: Range = Range { lo: -PLATFORM_MAX_LEN, hi: PLATFORM_MAX_LEN };

/// Exported functions with `f64` value parameters get a clone
/// (`name.guarded`) whose parameters are specialized to exact integers, and
/// the entry first tests its arguments at run time:
///
/// ```text
/// if (each f64 argument is an integer in GUARD_RANGE and not -0) {
///     return name.guarded(args)
/// }
/// ...the original body...
/// ```
///
/// On those arguments the integer code computes exactly what the double code
/// would (that is what specialization already relies on for internal
/// calls), and every other argument takes the original path, so behavior
/// is unchanged for every input. Returns the clones' and entries' ids.
fn guard_exported_entries(m: &Module) -> (Module, Vec<(FnId, FnId)>) {
    let all: BTreeSet<FnId> = (0..m.functions.len() as FnId).collect();
    guard_exported_entries_only(m, &all)
}

fn guard_exported_entries_only(m: &Module, only: &BTreeSet<FnId>) -> (Module, Vec<(FnId, FnId)>) {
    let mut out = m.clone();
    let mut ids = vec![];
    for (i, f) in m.functions.iter().enumerate() {
        let fid = i as FnId;
        let f64_params: Vec<usize> = f.param_tys().iter().enumerate().filter(|(_, t)| **t == Ty::F64).map(|(k, _)| k).collect();
        // The guarded call adds a frame, which moves the call depth limit's
        // trap, so only functions whose calls provably stay far below it.
        let shallow = call_chain(m, fid).is_some_and(|d| d < GUARD_MAX_CHAIN);
        // Not for functions with a contract: a prover of the compiled code
        // (Rattle) would have to follow the guard's floating-point test to
        // the copy's `requires`, and the entry's proved contract would be
        // lost.
        let contracted = !f.contract.requires.is_empty() || !f.contract.ensures.is_empty();
        if !f.exported || f64_params.is_empty() || !only.contains(&fid) || !shallow || contracted || f.modes.iter().any(|md| *md != ParamMode::Value) {
            continue;
        }
        let gid = out.functions.len() as FnId;
        let span = f.span;
        let num = |v: f64| Expr::new(ExprKind::Lit(Lit::F64(v)), Ty::F64, span);
        let and = |a: Expr, b: Expr| Expr::binary(BinOp::And, a, b, Ty::Bool, span);
        let mut c = f.clone();
        c.name = format!("{}.guarded", f.name);
        c.exported = false;
        out.functions.push(c);
        let mut guard: Option<Expr> = None;
        for &k in &f64_params {
            let p = f.params[k];
            let x = || Expr::var(p, Ty::F64, span);
            let integral = Expr::binary(BinOp::Eq, x(), Expr::intrinsic(Intrinsic::F64Trunc, vec![x()], Ty::F64, span), Ty::Bool, span);
            let lo = Expr::binary(BinOp::Ge, x(), num(GUARD_RANGE.lo as f64), Ty::Bool, span);
            let hi = Expr::binary(BinOp::Le, x(), num(GUARD_RANGE.hi as f64), Ty::Bool, span);
            // Not -0: zero, or 1/x positive (1/-0 is -Infinity).
            let not_zero = Expr::binary(BinOp::Ne, x(), num(0.0), Ty::Bool, span);
            let pos_zero = Expr::binary(BinOp::Gt, Expr::binary(BinOp::Div, num(1.0), x(), Ty::F64, span), num(0.0), Ty::Bool, span);
            let not_neg_zero = Expr::binary(BinOp::Or, not_zero, pos_zero, Ty::Bool, span);
            let g = and(and(and(integral, lo), hi), not_neg_zero);
            guard = Some(match guard {
                None => g,
                Some(acc) => and(acc, g),
            });
        }
        let args: Vec<Expr> = f.params.iter().map(|&p| Expr::var(p, f.locals[p as usize].ty.clone(), span)).collect();
        let call = Expr::new(ExprKind::Call(gid, args), f.ret.clone(), span);
        let then_ = if f.ret == Ty::Unit {
            vec![Stmt { kind: StmtKind::Expr(call), span }, Stmt { kind: StmtKind::Return(None), span }]
        } else {
            vec![Stmt { kind: StmtKind::Return(Some(call)), span }]
        };
        let mut body = vec![Stmt { kind: StmtKind::If { cond: guard.unwrap(), then_, else_: vec![] }, span }];
        body.extend(f.body.iter().cloned());
        out.functions[i].body = body;
        ids.push((gid, fid));
    }
    (out, ids)
}

/// Rounds of the specialization iteration before it gives up (and then
/// specializes nothing).
const FIXPOINT_ROUNDS: usize = 16;

/// Bounds a parameter range jumps to when it keeps moving (see `narrow_facts` and
/// `widen_facts`). Every one is exact in a double.
const PARAM_THRESHOLDS: &[i128] = &[
    -MAX_EXACT,
    -PLATFORM_MAX_LEN,
    -(1 << 31),
    -1,
    0,
    1,
    255,
    65535,
    (1 << 31) - 1,
    (1 << 32) - 1,
    PLATFORM_MAX_LEN,
    MAX_EXACT,
];

/// The specialization fixpoint. Guarded clones' facts are fixed by their
/// guard (except parameters the body reassigns with non-integers).
///
/// **What makes a result sound.** A round lowers the module under assumed
/// facts `A`: each specialized parameter `p` of an internal function `f`
/// holds, on entry, an exact integer in `A(f, p)`. The round also observes,
/// at every call site, the range of each argument under the same
/// assumptions, and `O(f, p)` is their hull. A round's lowering is accepted
/// only when it is a *post-fixpoint*: for every assumed `A(f, p)`, the
/// observed `O(f, p)` is an exact integer range within it (`covers`).
/// Equality is not needed. By induction on the order of call and return
/// events in any run that starts at an exported entry:
///
/// * an exported entry assumes nothing, and a guarded clone is called only
///   from its entry, behind the run-time test that establishes its facts;
/// * a call to `f` happens in a caller whose own entry facts held (an
///   earlier event), and whose analysis is valid for that activation once
///   every callee return value it used so far lies in that callee's return
///   range (returns of activations that ended earlier, each with valid
///   entry facts). So the argument lies in the range the analysis observed
///   at that site, within `O(f, p)`, hence within `A(f, p)`;
/// * a return of `f` from an activation whose entry facts held lies in the
///   return range computed under `A`, by the same validity.
///
/// So every activation of every specialized function meets `A`, which is
/// all the lowered code relies on. Nothing else about the iteration
/// (starting point, widening, narrowing jumps, round limit) matters for
/// soundness: those only choose which assumptions get tried, and any
/// candidate that is not a post-fixpoint is discarded.
///
/// **How candidates are chosen.** Requiring equality never terminates when
/// a function's result feeds its own argument (`i = skip(data, i + 1)`):
/// each round moves a bound by one. So:
///
/// 1. Start optimistic: every internal `f64` value parameter is an integer
///    in ±(2^47 − 1). Until a post-fixpoint is found, *widen*: a range the
///    observations leave jumps outward to the next threshold, and a
///    parameter observed as a non-integer loses its fact. This only ever
///    loosens, so it ends.
/// 2. From a post-fixpoint, *narrow*: the next candidate is what was
///    observed. A bound that tightened in two consecutive post-fixpoint
///    rounds jumps on, to the next threshold past the observed bound (from
///    −2^47 + 2 to −2^31, then −1, then 0). A jump is only a guess: if it is
///    not a post-fixpoint, the iteration returns to the last one and
///    continues without jumps.
///
/// The result is the last post-fixpoint found (an exact fixpoint ends the
/// iteration early).
fn lower_fixpoint(m: &Module, guarded: &[(FnId, FnId)]) -> (Module, Report, ParamFacts) {
    let fixed = |rejected: &BTreeSet<(FnId, usize)>, facts: &mut ParamFacts| {
        for &(g, _) in guarded {
            let f = &m.functions[g as usize];
            let v: Vec<Option<Range>> = f.param_tys().iter().enumerate().map(|(i, t)| (*t == Ty::F64 && !rejected.contains(&(g, i))).then_some(GUARD_RANGE)).collect();
            facts.insert(g, v);
        }
    };
    let mut facts: ParamFacts = HashMap::new();
    for (fid, f) in m.functions.iter().enumerate() {
        if f.exported || is_recursive(m, fid as FnId) {
            continue;
        }
        let v: Vec<Option<Range>> = f
            .param_tys()
            .iter()
            .enumerate()
            .map(|(i, t)| (*t == Ty::F64 && f.mode(i) == ParamMode::Value).then_some(Range { lo: -PLATFORM_MAX_LEN, hi: PLATFORM_MAX_LEN }))
            .collect();
        if v.iter().any(|x| x.is_some()) {
            facts.insert(fid as FnId, v);
        }
    }
    fixed(&BTreeSet::new(), &mut facts);
    // Parameters rejected in any round stay rejected. Otherwise a guarded
    // parameter rejected in one round gets its fixed facts back in the
    // next, and the iteration flips between the two until it gives up.
    let mut rejected_ever: BTreeSet<(FnId, usize)> = BTreeSet::new();
    // The last post-fixpoint: its lowering, report, assumed and observed facts.
    let mut best: Option<(Module, Report, ParamFacts, ParamFacts)> = None;
    let mut jumps = true;
    let mut jumped = false;
    for _ in 0..FIXPOINT_ROUNDS {
        let (out, report, obs, rejected) = lower_with(m, &facts);
        rejected_ever.extend(rejected);
        let rejected = rejected_ever.clone();
        let mut next = derive_facts(m, &obs, &rejected);
        fixed(&rejected, &mut next);
        let post = covers(&facts, &next);
        if std::env::var_os("ZONI_DEBUG_NUMBERS").is_some() {
            eprintln!("numbers: assumed {facts:?}\n         observed {next:?}\n         rejected {rejected:?}\n         post-fixpoint {post}");
        }
        if post {
            if next == facts {
                return (out, report, facts);
            }
            let prev = best.as_ref().filter(|_| jumps).map(|b| &b.2);
            let mut cand = narrow_facts(&facts, &next, prev);
            fixed(&rejected, &mut cand);
            jumped = cand != next;
            best = Some((out, report, facts, next));
            facts = cand;
        } else if let Some(b) = &best {
            if !jumped {
                // A plain narrowing step that is not a post-fixpoint: keep
                // the last one.
                break;
            }
            // The jump was too far. Take the plain step instead.
            jumps = false;
            jumped = false;
            facts = b.3.clone();
        } else {
            facts = widen_facts(&facts, &next);
        }
    }
    if let Some((out, report, facts, _)) = best {
        return (out, report, facts);
    }
    // No post-fixpoint: nothing is specialized, so the guards are
    // pointless; the caller drops them when it sees no facts.
    let (out, report, _, _) = lower_with(m, &HashMap::new());
    (out, report, HashMap::new())
}

/// Is every assumed parameter range met at every call site: observed as an
/// exact integer within it? (Parameters assumed nothing about are free.)
fn covers(assumed: &ParamFacts, observed: &ParamFacts) -> bool {
    assumed.iter().all(|(fid, rs)| {
        rs.iter().enumerate().all(|(i, a)| match a {
            None => true,
            Some(a) => observed.get(fid).and_then(|o| o.get(i).copied().flatten()).is_some_and(|o| a.lo <= o.lo && o.hi <= a.hi),
        })
    })
}

/// The next candidate before any post-fixpoint: every assumed range the
/// observations leave jumps outward to the next threshold that holds them,
/// and a parameter observed as a non-integer loses its fact. Parameters
/// assumed nothing about stay so, which makes this iteration end.
fn widen_facts(assumed: &ParamFacts, observed: &ParamFacts) -> ParamFacts {
    let mut out: ParamFacts = HashMap::new();
    for (fid, rs) in assumed {
        let v: Vec<Option<Range>> = rs
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let a = (*a)?;
                let o = observed.get(fid).and_then(|o| o.get(i).copied().flatten())?;
                let lo = if o.lo < a.lo { PARAM_THRESHOLDS.iter().rev().copied().find(|&t| t <= o.lo)? } else { a.lo };
                let hi = if o.hi > a.hi { PARAM_THRESHOLDS.iter().copied().find(|&t| t >= o.hi)? } else { a.hi };
                Range { lo, hi }.exact()
            })
            .collect();
        if v.iter().any(|x| x.is_some()) {
            out.insert(*fid, v);
        }
    }
    out
}

/// The next candidate after the post-fixpoint `assumed`: what was
/// observed, except that a bound which also tightened in the step before
/// (`prev` to `assumed`) jumps on to the next threshold past it, as long as
/// the range stays non-empty.
fn narrow_facts(assumed: &ParamFacts, observed: &ParamFacts, prev: Option<&ParamFacts>) -> ParamFacts {
    let mut out = observed.clone();
    let Some(prev) = prev else { return out };
    for (fid, os) in out.iter_mut() {
        for (i, o) in os.iter_mut().enumerate() {
            let get = |f: &ParamFacts| f.get(fid).and_then(|v| v.get(i).copied().flatten());
            let (Some(r), Some(a), Some(p)) = (o.as_mut(), get(assumed), get(prev)) else { continue };
            if r.lo > a.lo && a.lo > p.lo {
                if let Some(t) = PARAM_THRESHOLDS.iter().copied().find(|&t| t >= r.lo).filter(|&t| t <= r.hi) {
                    r.lo = t;
                }
            }
            if r.hi < a.hi && a.hi < p.hi {
                if let Some(t) = PARAM_THRESHOLDS.iter().rev().copied().find(|&t| t <= r.hi).filter(|&t| t >= r.lo) {
                    r.hi = t;
                }
            }
        }
    }
    out
}

/// Give exported functions with f64 parameters that are called from inside
/// the module an internal clone, and point the internal calls at it.
fn clone_internal_entries(m: &Module) -> Module {
    let mut out = m.clone();
    let mut map: HashMap<FnId, FnId> = HashMap::new();
    for (i, f) in m.functions.iter().enumerate() {
        let fid = i as FnId;
        let has_f64 = f.param_tys().iter().any(|t| *t == Ty::F64);
        let called = (0..m.functions.len() as FnId).any(|g| callees(m, g).contains(&fid));
        if f.exported && has_f64 && called && f.modes.iter().all(|md| *md == ParamMode::Value) {
            let mut c = f.clone();
            c.name = format!("{}.internal", f.name);
            c.exported = false;
            map.insert(fid, out.functions.len() as FnId);
            out.functions.push(c);
        }
    }
    if map.is_empty() {
        return out;
    }
    for f in &mut out.functions {
        redirect_block(&mut f.body, &map);
    }
    out
}

fn redirect_block(b: &mut Block, map: &HashMap<FnId, FnId>) {
    for s in b {
        match &mut s.kind {
            StmtKind::Let { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::AssignField { value: e, .. } | StmtKind::Expr(e) => redirect_expr(e, map),
            StmtKind::JsStore { slice, index, value } => {
                redirect_expr(slice, map);
                redirect_expr(index, map);
                redirect_expr(value, map);
            }
            StmtKind::Return(Some(e)) => redirect_expr(e, map),
            StmtKind::If { cond, then_, else_ } => {
                redirect_expr(cond, map);
                redirect_block(then_, map);
                redirect_block(else_, map);
            }
            StmtKind::While { cond, body, step, inv, dec } => {
                redirect_expr(cond, map);
                redirect_block(body, map);
                redirect_block(step, map);
                for i in inv.iter_mut().chain(dec.iter_mut()) {
                    redirect_expr(i, map);
                }
            }
            _ => {}
        }
    }
}

fn redirect_expr(e: &mut Expr, map: &HashMap<FnId, FnId>) {
    if let ExprKind::Call(f, _) = &mut e.kind {
        if let Some(n) = map.get(f) {
            *f = *n;
        }
    }
    map_children_mut(e, &mut |c| redirect_expr(c, map));
}

fn derive_facts(m: &Module, obs: &Observations, rejected: &BTreeSet<(FnId, usize)>) -> ParamFacts {
    let mut acc: HashMap<(FnId, usize), Option<Range>> = HashMap::new();
    for (f, i, r) in obs {
        let e = acc.entry((*f, *i)).or_insert(*r);
        *e = match (*e, r) {
            (Some(a), Some(b)) => Some(a.hull(*b)),
            _ => None,
        };
    }
    let mut out: ParamFacts = HashMap::new();
    for (fid, f) in m.functions.iter().enumerate() {
        let fid = fid as FnId;
        if f.exported || is_recursive(m, fid) {
            continue;
        }
        let tys = f.param_tys();
        let facts: Vec<Option<Range>> = tys
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if *t != Ty::F64 || f.mode(i) != ParamMode::Value || rejected.contains(&(fid, i)) {
                    return None;
                }
                acc.get(&(fid, i)).copied().flatten().and_then(|r| r.exact())
            })
            .collect();
        if facts.iter().any(|x| x.is_some()) {
            out.insert(fid, facts);
        }
    }
    out
}

fn lower_with(m: &Module, facts: &ParamFacts) -> (Module, Report, Observations, BTreeSet<(FnId, usize)>) {
    let mut out = m.clone();
    let mut obs: Observations = vec![];
    let mut rejected = BTreeSet::new();
    let mut report = Report::default();
    // Return ranges of already-lowered functions, for interprocedural use.
    let mut ret_ranges: HashMap<FnId, Range> = HashMap::new();
    // Lower callees before callers where possible.
    let order = callee_first_order(m);
    let mut reports: HashMap<FnId, FunctionReport> = HashMap::new();
    // Specialized parameter types are part of each callee's signature from
    // the start, so callers lowered first already pass integers.
    for (fid, fs) in facts {
        for (i, r) in fs.iter().enumerate() {
            if r.is_some() {
                let p = out.functions[*fid as usize].params[i];
                out.functions[*fid as usize].locals[p as usize].ty = I64;
            }
        }
    }
    for fid in order {
        let f = &m.functions[fid as usize];
        let (nf, rep, rr, mut o, rj) = lower_function(m, &out, fid, f, &ret_ranges, facts);
        obs.append(&mut o);
        rejected.extend(rj);
        if let Some(r) = rr {
            ret_ranges.insert(fid, r);
        }
        out.functions[fid as usize] = nf;
        reports.insert(fid, rep);
    }
    // Callers lowered before a callee was retyped (recursion) must not see a
    // changed signature: re-adapt every call site to the final signatures.
    for fid in 0..out.functions.len() {
        let f = out.functions[fid].clone();
        let mut f2 = f.clone();
        adapt_calls_block(&out, &mut f2.body);
        out.functions[fid] = f2;
    }
    for fid in 0..m.functions.len() as FnId {
        if let Some(r) = reports.remove(&fid) {
            report.functions.push(r);
        }
    }
    (out, report, obs, rejected)
}

fn callees(m: &Module, f: FnId) -> Vec<FnId> {
    let mut out = vec![];
    walk_block_exprs(&m.functions[f as usize].body, &mut |e| {
        if let ExprKind::Call(c, _) = &e.kind {
            out.push(*c);
        }
    });
    out
}

/// Guarded entries only for functions whose longest call chain has fewer
/// frames than this. Every engine's call depth limit is at least 1,000
/// (the interpreter's default), so one extra frame cannot reach it.
const GUARD_MAX_CHAIN: usize = 256;

/// The most frames a call to `f` can stack (counting `f`), or `None` when
/// it can reach a recursive function.
fn call_chain(m: &Module, f: FnId) -> Option<usize> {
    fn go(m: &Module, f: FnId, memo: &mut Vec<Option<Option<usize>>>, on: &mut Vec<bool>) -> Option<usize> {
        if on[f as usize] {
            return None;
        }
        if let Some(d) = memo[f as usize] {
            return d;
        }
        on[f as usize] = true;
        let mut best = Some(1);
        for g in callees(m, f) {
            best = match (best, go(m, g, memo, on)) {
                (Some(b), Some(d)) => Some(b.max(d + 1)),
                _ => None,
            };
            if best.is_none() {
                break;
            }
        }
        on[f as usize] = false;
        memo[f as usize] = Some(best);
        best
    }
    go(m, f, &mut vec![None; m.functions.len()], &mut vec![false; m.functions.len()])
}

/// Can `f` reach itself through calls?
fn is_recursive(m: &Module, f: FnId) -> bool {
    let mut stack = callees(m, f);
    let mut seen = vec![false; m.functions.len()];
    while let Some(g) = stack.pop() {
        if g == f {
            return true;
        }
        if !std::mem::replace(&mut seen[g as usize], true) {
            stack.extend(callees(m, g));
        }
    }
    false
}

fn callee_first_order(m: &Module) -> Vec<FnId> {
    fn visit(m: &Module, f: FnId, seen: &mut Vec<u8>, out: &mut Vec<FnId>) {
        if seen[f as usize] != 0 {
            return;
        }
        seen[f as usize] = 1;
        let mut callees = vec![];
        walk_block_exprs(&m.functions[f as usize].body, &mut |e| {
            if let ExprKind::Call(c, _) = &e.kind {
                callees.push(*c);
            }
        });
        for c in callees {
            visit(m, c, seen, out);
        }
        seen[f as usize] = 2;
        out.push(f);
    }
    let mut seen = vec![0u8; m.functions.len()];
    let mut out = vec![];
    for f in 0..m.functions.len() as FnId {
        visit(m, f, &mut seen, &mut out);
    }
    out
}

struct Lowerer<'a> {
    #[allow(dead_code)]
    module: &'a Module,
    /// The partially lowered module: signatures of already-lowered callees.
    lowered: &'a Module,
    f: &'a Function,
    fid: FnId,
    ret_ranges: &'a HashMap<FnId, Range>,
    facts: &'a ParamFacts,
    /// Argument ranges seen at call sites (round 1).
    obs: Observations,
    /// Locals whose every definition has an integer form (decided after the
    /// analysis round).
    retyped: BTreeSet<VarId>,
    /// Analysis round: does every definition seen so far have integer form?
    def_ok: BTreeMap<VarId, bool>,
    ret_range: Option<Range>,
    ret_ok: bool,
    loop_stack: Vec<(Env, Env)>,
    extra_locals: Vec<Local>,
    report: FunctionReport,
    rewriting: bool,
    /// The first round decides representations; only it records facts.
    round1: bool,
}

fn lower_function(
    m: &Module,
    lowered: &Module,
    fid: FnId,
    f: &Function,
    ret_ranges: &HashMap<FnId, Range>,
    facts: &ParamFacts,
) -> (Function, FunctionReport, Option<Range>, Observations, Vec<(FnId, usize)>) {
    let mut lw = Lowerer {
        module: m,
        lowered,
        f,
        fid,
        ret_ranges,
        facts,
        obs: vec![],
        retyped: BTreeSet::new(),
        def_ok: BTreeMap::new(),
        ret_range: None,
        ret_ok: true,
        loop_stack: vec![],
        extra_locals: vec![],
        report: FunctionReport { name: f.name.clone(), ..Default::default() },
        rewriting: false,
        round1: true,
    };
    // Round 1: analysis only, deciding which locals can be retyped.
    let mut env = Env::start();
    for &p in &f.params {
        if let Ty::Slice(_) = f.locals[p as usize].ty {
            env.min_len.insert(p, 0);
        }
    }
    let own = facts.get(&fid).cloned().unwrap_or_default();
    for (i, &p) in f.params.iter().enumerate() {
        match own.get(i).copied().flatten() {
            Some(r) => {
                env.ranges.insert(p, r);
                lw.note_def(p, true);
            }
            // The value on entry is any double, so a parameter that is only
            // ever assigned integers still cannot be retyped.
            None => lw.note_def(p, false),
        }
    }
    let entry = env.clone();
    let _ = lw.block(&f.body, entry.clone());
    // A specialized parameter that is reassigned with a non-integer value
    // cannot stay specialized.
    let mut rejected = vec![];
    for (i, r) in own.iter().enumerate() {
        if r.is_some() && lw.def_ok.get(&f.params[i]) == Some(&false) {
            rejected.push((fid, i));
        }
    }
    lw.retyped = lw
        .def_ok
        .iter()
        .filter(|(v, ok)| **ok && matches!(f.locals[**v as usize].ty, Ty::F64))
        .map(|(v, _)| *v)
        .collect();
    let ret_int = lw.ret_ok
        && lw.ret_range.is_some()
        && (f.ret == Ty::F64 || f.ret == Ty::option(Ty::F64))
        && !is_recursive(m, fid);
    let ret_range = if ret_int { lw.ret_range } else { None };

    // Round 2: rewrite with the decisions fixed.
    lw.round1 = false;
    lw.extra_locals.clear();
    lw.rewriting = true;
    lw.ret_ok = ret_int;
    lw.ret_range = ret_range;
    lw.report = FunctionReport { name: f.name.clone(), ..Default::default() };
    let (body, _) = lw.block(&f.body, entry);
    let mut nf = f.clone();
    nf.body = body;
    // Contract clauses are proved and checked on the source Core. The
    // lowered function keeps those with an exact restatement over its new
    // types (the Rattle backend states them for Rattle to prove about the
    // compiled code). Without all of its `requires`, a contract says nothing.
    let rs = lw.restate();
    // In a `requires`, a specialized parameter is restated over the range
    // every call passes, which `state_param_facts` adds as a `requires`
    // ahead of these. Elsewhere a parameter is not restated (journal E21).
    let spec: BTreeMap<VarId, Range> = f
        .params
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((*p, own.get(i).copied().flatten()?)))
        .filter(|(p, _)| lw.retyped.contains(p))
        .collect();
    // Only the stated bounds count (the others widen to ±2^53, the range of
    // any retyped value), so the restatement is exact for every integer
    // argument the lowered `requires` admit, without this analysis' facts.
    let spec: BTreeMap<VarId, Range> = spec
        .into_iter()
        .map(|(p, r)| {
            let (lo, hi) = stated_bounds(r);
            (p, Range { lo: lo.unwrap_or(-MAX_EXACT), hi: hi.unwrap_or(MAX_EXACT) })
        })
        .collect();
    let rs_req = crate::restate::Restate { params: Some(&spec), ..lw.restate() };
    let c = &f.contract;
    match c.requires.iter().map(|e| rs_req.clause(e)).collect::<Option<Vec<_>>>() {
        Some(reqs) => {
            let first_implied = c.ensures.len() - c.implied.min(c.ensures.len());
            let (mut ens, mut implied) = (vec![], 0);
            for (i, e) in c.ensures.iter().enumerate() {
                if let Some(x) = rs.clause(e) {
                    ens.push(x);
                    implied += usize::from(i >= first_implied);
                }
            }
            nf.contract.unrestated = c.ensures.len() - ens.len();
            nf.contract.requires = reqs;
            nf.contract.ensures = ens;
            nf.contract.implied = implied;
        }
        None => {
            nf.contract.unrestated = c.ensures.len();
            nf.contract.requires_unrestated = true;
            nf.contract.requires.clear();
            nf.contract.ensures.clear();
            nf.contract.implied = 0;
        }
    }
    for &v in &lw.retyped {
        nf.locals[v as usize].ty = I64;
    }
    nf.locals.extend(lw.extra_locals.drain(..));
    if ret_int {
        nf.ret = if f.ret == Ty::F64 { I64 } else { opt_i64() };
    }
    let mut rep = lw.report;
    rep.retyped_locals = lw
        .retyped
        .iter()
        .map(|v| (f.locals[*v as usize].name.clone(), Range { lo: -MAX_EXACT, hi: MAX_EXACT }))
        .collect();
    rep.return_range = ret_range;
    let obs = std::mem::take(&mut lw.obs);
    (nf, rep, ret_range, obs, rejected)
}

impl Lowerer<'_> {
    fn restate(&self) -> crate::restate::Restate<'_> {
        crate::restate::Restate { f: self.f, retyped: &self.retyped, ret: if self.ret_ok { self.ret_range } else { None }, params: None }
    }

    fn note_def(&mut self, v: VarId, ok: bool) {
        if !self.round1 {
            return;
        }
        let e = self.def_ok.entry(v).or_insert(true);
        *e &= ok;
    }

    fn block(&mut self, b: &Block, mut env: Env) -> (Block, Env) {
        let mut out = vec![];
        for s in b {
            if !env.reachable {
                if !self.rewriting || self.round1 {
                    // Round 1 does not let unreachable code affect decisions.
                    out.push(s.clone());
                    continue;
                }
                // Code the analysis proves unreachable may mention locals
                // retyped to i64 with f64 values. It becomes a trap
                // (`unwrap(None)`), so it stays valid Core, a prover is asked
                // to show it unreachable, and if the analysis were wrong the
                // program would trap rather than compute something else.
                let span = s.span;
                // Inside `while true`, which Core and every backend treat as
                // diverging, so no path is left without a return.
                let none = Expr::new(ExprKind::None, Ty::option(Ty::Bool), span);
                let trap = Stmt { kind: StmtKind::Expr(Expr::intrinsic(Intrinsic::Unwrap, vec![none], Ty::Bool, span)), span };
                let yes = Expr::new(ExprKind::Lit(Lit::Bool(true)), Ty::Bool, span);
                out.push(Stmt { kind: StmtKind::While { cond: yes, body: vec![trap], step: vec![], inv: vec![], dec: vec![] }, span });
                break;
            }
            let (mut ss, e2) = self.stmt(s, env);
            out.append(&mut ss);
            env = e2;
        }
        (out, env)
    }

    /// Forget what an expression may change through in-out arguments before
    /// it is evaluated, so reads after the call see no stale facts. Writes
    /// through in-out arguments are definitions with no integer form.
    fn pre_kill(&mut self, env: &mut Env, e: &Expr) {
        for t in self.inout_targets(e) {
            if self.f.locals.get(t as usize).is_some_and(|l| l.ty == Ty::F64) {
                self.note_def(t, false);
            }
            env.kill(t);
        }
    }

    fn stmt(&mut self, s: &Stmt, mut env: Env) -> (Block, Env) {
        let span = s.span;
        let mk = |kind| vec![Stmt { kind, span }];
        match &s.kind {
            StmtKind::Let { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::AssignField { value: e, .. } | StmtKind::If { cond: e, .. } | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                self.pre_kill(&mut env, e)
            }
            StmtKind::While { cond, .. } => self.pre_kill(&mut env, cond),
            StmtKind::JsStore { slice, index, value } => {
                self.pre_kill(&mut env, slice);
                self.pre_kill(&mut env, index);
                self.pre_kill(&mut env, value);
            }
            _ => {}
        }
        match &s.kind {
            StmtKind::Let { var, init } | StmtKind::Assign { var, value: init } => {
                let is_let = matches!(s.kind, StmtKind::Let { .. });
                let mut env = env;
                let (value, range) = self.define(*var, init, &env);
                let changed = self.inout_targets(init);
                for v in &changed {
                    env.kill(*v);
                }
                // Relational facts hold only for an exact integer value.
                let form = if range.is_some() && changed.is_empty() { lin(init) } else { None };
                match form {
                    // x = x + c: every relation of x moves by c.
                    Some((Some(Node::V(y)), c)) if y == *var => {
                        env.shift(*var, c);
                        env.lt_len.retain(|(i, _)| i != var);
                        env.ranges.remove(var);
                    }
                    _ => env.kill(*var),
                }
                if let Some(r) = range {
                    env.ranges.insert(*var, r);
                }
                if range.is_some() && changed.is_empty() {
                    self.relate(&mut env, *var, init, form);
                }
                if let Ty::Slice(_) = init.ty {
                    if let Some(n) = self.min_len_of(init, &env) {
                        env.min_len.insert(*var, n);
                    }
                }
                if matches!(value.kind, ExprKind::Some(_)) {
                    env.some.insert(*var);
                }
                env.tighten();
                let kind = if is_let {
                    StmtKind::Let { var: *var, init: value }
                } else {
                    StmtKind::Assign { var: *var, value }
                };
                (mk(kind), env)
            }
            StmtKind::AssignField { var, path, value } => {
                let mut env = env;
                let v = self.any(value, &env);
                env.kill(*var);
                for t in self.inout_targets(value) {
                    env.kill(t);
                }
                (mk(StmtKind::AssignField { var: *var, path: path.clone(), value: v }), env)
            }
            StmtKind::JsStore { slice, index, value } => {
                // The analysis knows lengths and ranges of locals, never what
                // a buffer holds, so a store changes no fact.
                let sl = self.any(slice, &env);
                let index = match self.num(index, &env) {
                    // The same element, or none: an exact integer is in
                    // range as an i64 exactly when it is as a double.
                    Num::Int(i, _) => i,
                    Num::Float(i) => i,
                };
                let value = self.any(value, &env);
                let mut env = env;
                for t in self.inout_targets(slice).into_iter().chain(self.inout_targets(&index)).chain(self.inout_targets(&value)) {
                    env.kill(t);
                }
                (mk(StmtKind::JsStore { slice: sl, index, value }), env)
            }
            StmtKind::If { cond, then_, else_ } => {
                let c = self.boolean(cond, &env);
                let mut te = self.refine(&env, cond, true);
                let mut ee = self.refine(&env, cond, false);
                for t in self.inout_targets(cond) {
                    te.kill(t);
                    ee.kill(t);
                }
                let (tb, to) = self.block(then_, te);
                let (eb, eo) = self.block(else_, ee);
                (mk(StmtKind::If { cond: c, then_: tb, else_: eb }), to.join(&eo))
            }
            StmtKind::While { cond, body, step, inv, .. } => {
                let was = self.rewriting;
                // Fixpoint without rewriting.
                self.rewriting = false;
                let mut head = env.clone();
                let mut converged = false;
                for _ in 0..64 {
                    let next = self.loop_once(cond, body, step, &head).0;
                    let widened = head.widen(&env.join(&next));
                    if widened == head {
                        converged = true;
                        break;
                    }
                    head = widened;
                }
                if !converged {
                    // No fixpoint: assume nothing about what the loop changes.
                    head = env.clone();
                    let mut changed = BTreeSet::new();
                    self.assigned(cond, body, step, &mut changed);
                    for v in changed {
                        head.kill(v);
                    }
                }
                self.rewriting = was;
                let (next, exit, (c, b2, s2)) = self.loop_once(cond, body, step, &head);
                let _ = next;
                // Invariants with an exact restatement stay (dropping one only
                // weakens what a later prover is asked to show).
                let mut inv: Vec<Expr> = {
                    let rs = self.restate();
                    inv.iter().filter_map(|e| rs.clause(e)).collect()
                };
                // What the analysis knows at the loop head becomes invariants
                // too, so a prover (Z3, Rattle) can check it independently
                // instead of trusting this pass.
                if self.rewriting && !self.round1 {
                    inv.extend(self.inferred_invariants(&head, s.span));
                }
                // Termination measures are not carried over: termination is
                // proved on the source's Core (journal E29), and a measure
                // over lowered types would need its own restatement.
                (mk(StmtKind::While { cond: c, body: b2, step: s2, inv, dec: vec![] }), exit)
            }
            StmtKind::Break => {
                if let Some((brk, _)) = self.loop_stack.last_mut() {
                    *brk = brk.join(&env);
                }
                (mk(StmtKind::Break), Env::dead())
            }
            StmtKind::Continue => {
                if let Some((_, cont)) = self.loop_stack.last_mut() {
                    *cont = cont.join(&env);
                }
                (mk(StmtKind::Continue), Env::dead())
            }
            StmtKind::Return(e) => {
                let e2 = e.as_ref().map(|e| self.ret_value(e, &env));
                (mk(StmtKind::Return(e2)), Env::dead())
            }
            StmtKind::Expr(e) => {
                let x = self.any(e, &env);
                let mut env = env;
                for t in self.inout_targets(e) {
                    env.kill(t);
                }
                (mk(StmtKind::Expr(x)), env)
            }
        }
    }

    /// A node as an i64 expression of the lowered code, if it has one.
    /// A node as an expression of its own lowered type (no conversion).
    fn node_native(&self, n: Node, span: Span) -> Option<Expr> {
        match n {
            Node::V(v) => {
                let l = self.f.locals.get(v as usize)?;
                if self.retyped.contains(&v) {
                    Some(Expr::var(v, I64, span))
                } else if let Ty::Int(t) = l.ty {
                    Some(Expr::var(v, Ty::Int(t), span))
                } else {
                    None
                }
            }
            Node::Len(s) => {
                let l = self.f.locals.get(s as usize)?;
                if !matches!(l.ty, Ty::Slice(_) | Ty::Vec(_)) {
                    return None;
                }
                let sv = Expr::var(s, l.ty.clone(), span);
                Some(Expr::new(ExprKind::Len(Box::new(sv)), Ty::Int(IntTy::Usize), span))
            }
        }
    }

    /// A node as an `i64`, when the conversion is provably defined without
    /// this analysis' own assumptions: lengths (every prover knows a slice
    /// is shorter than 2^63), types narrower than 64 bits, and `u64` or
    /// `usize` locals whose range bound (stated first) is below the
    /// platform's length limit.
    fn node_i64(&self, n: Node, head: &Env, span: Span) -> Option<Expr> {
        let x = self.node_native(n, span)?;
        let wide = matches!(x.ty, Ty::Int(IntTy::U64 | IntTy::Usize));
        let ok = match n {
            Node::Len(_) => true,
            Node::V(v) => !wide || head.ranges.get(&v).is_some_and(|r| r.hi < PLATFORM_MAX_LEN / 2),
        };
        ok.then(|| widen_to_i64(x, span))
    }

    /// The facts of a loop-head environment as clauses over the lowered
    /// code: range bounds first (they make the differences well defined),
    /// then difference constraints not already implied by the ranges.
    /// Clause arithmetic is mathematical, so sums cannot overflow; a clause
    /// between two values of one type is stated in that type, with no
    /// conversion a prover would have to show defined.
    fn inferred_invariants(&self, head: &Env, span: Span) -> Vec<Expr> {
        if !head.reachable {
            return vec![];
        }
        let lit_in = |v: i128, t: &Ty| -> Option<Expr> {
            let Ty::Int(it) = t else { return None };
            Range::of_ty(*it).contains(v).then(|| int_lit(v, *it, span))
        };
        let le = |a: Expr, b: Expr| Expr::binary(BinOp::Le, a, b, Ty::Bool, span);
        let mut out = vec![];
        let range_of = |n: Node| -> Option<Range> {
            match n {
                Node::V(v) => head.ranges.get(&v).copied(),
                Node::Len(s) => Some(Range { lo: head.min_len.get(&s).copied().unwrap_or(0), hi: i128::MAX }),
            }
        };
        for (&v, r) in &head.ranges {
            let Some(x) = self.node_native(Node::V(v), span) else { continue };
            let ty_range = match self.f.locals[v as usize].ty {
                Ty::Int(t) if !self.retyped.contains(&v) => Range::of_ty(t),
                _ => Range { lo: -MAX_EXACT, hi: MAX_EXACT },
            };
            // Bounds near or past the platform's length limit (an index
            // below a length is at most 2^47 - 2) come from that assumption,
            // which other provers do not share (Rattle allows longer
            // slices); the difference constraints carry what matters.
            // Leaving a fact out is always sound.
            let near_limit = |b: i128| b.abs() >= PLATFORM_MAX_LEN / 2;
            if r.lo > ty_range.lo && !near_limit(r.lo) {
                if let Some(l) = lit_in(r.lo, &x.ty) {
                    out.push(le(l, x.clone()));
                }
            }
            if r.hi < ty_range.hi && !near_limit(r.hi) {
                if let Some(h) = lit_in(r.hi, &x.ty) {
                    out.push(le(x, h));
                }
            }
        }
        for (&s, &m) in &head.min_len {
            if m > 0 {
                if let Some(x) = self.node_native(Node::Len(s), span) {
                    if let Some(l) = lit_in(m, &x.ty) {
                        out.push(le(l, x));
                    }
                }
            }
        }
        for (&(a, b), &k) in &head.diff {
            // Implied by the ranges?
            if let (Some(ra), Some(rb)) = (range_of(a), range_of(b)) {
                if ra.hi != i128::MAX && ra.hi.checked_sub(rb.lo).is_some_and(|d| d <= k) {
                    continue;
                }
            }
            if k.abs() > MAX_EXACT {
                continue;
            }
            let (Some(xn), Some(yn)) = (self.node_native(a, span), self.node_native(b, span)) else { continue };
            let (x, y) = if xn.ty == yn.ty {
                (xn, yn)
            } else {
                let (Some(x), Some(y)) = (self.node_i64(a, head, span), self.node_i64(b, head, span)) else { continue };
                (x, y)
            };
            let t = x.ty.clone();
            // a - b <= k, as a <= b + k (or a + |k| <= b), with no
            // subtraction that could leave the range.
            let clause = match k.cmp(&0) {
                std::cmp::Ordering::Equal => Some(le(x, y)),
                std::cmp::Ordering::Greater => lit_in(k, &t).map(|l| le(x, Expr::binary(BinOp::Add, y, l, t.clone(), span))),
                std::cmp::Ordering::Less => lit_in(-k, &t).map(|l| le(Expr::binary(BinOp::Add, x, l, t.clone(), span), y)),
            };
            out.extend(clause);
        }
        out
    }

    /// Locals that calls in `e` change through in-out parameters.
    fn inout_targets(&self, e: &Expr) -> Vec<VarId> {
        let mut out = vec![];
        walk_expr(e, &mut |x| {
            if let ExprKind::Call(fid, args) = &x.kind {
                let callee = &self.module.functions[*fid as usize];
                for (i, a) in args.iter().enumerate() {
                    if callee.mode(i) == ParamMode::InOut {
                        if let Some(v) = place_root(a) {
                            out.push(v);
                        }
                    }
                }
            }
        });
        out
    }

    /// Every local a loop may change.
    fn assigned(&self, cond: &Expr, body: &Block, step: &Block, out: &mut BTreeSet<VarId>) {
        out.extend(self.inout_targets(cond));
        for b in [body, step] {
            self.assigned_block(b, out);
        }
    }

    fn assigned_block(&self, b: &Block, out: &mut BTreeSet<VarId>) {
        for s in b {
            match &s.kind {
                StmtKind::Let { var, init: e } | StmtKind::Assign { var, value: e } | StmtKind::AssignField { var, value: e, .. } => {
                    out.insert(*var);
                    out.extend(self.inout_targets(e));
                }
                StmtKind::Expr(e) | StmtKind::Return(Some(e)) => out.extend(self.inout_targets(e)),
                StmtKind::JsStore { slice, index, value } => {
                    for e in [slice, index, value] {
                        out.extend(self.inout_targets(e));
                    }
                }
                StmtKind::If { cond, then_, else_ } => {
                    out.extend(self.inout_targets(cond));
                    self.assigned_block(then_, out);
                    self.assigned_block(else_, out);
                }
                StmtKind::While { cond, body, step, .. } => self.assigned(cond, body, step, out),
                _ => {}
            }
        }
    }

    /// Record how `var`, just defined from `init`, relates to other
    /// quantities: `var = y + c`, `var = min(..)`/`max(..)`, or a constant.
    fn relate(&self, env: &mut Env, var: VarId, init: &Expr, form: Option<(Option<Node>, i128)>) {
        let x = Node::V(var);
        match form {
            Some((Some(Node::V(y)), _)) if y == var => {}
            Some((Some(n), c)) => {
                env.add_diff(x, n, c);
                env.add_diff(n, x, -c);
            }
            Some((None, c)) => {
                // A constant: relate it to every bounded quantity, so the
                // relation survives when loops widen the ranges.
                const BOUND: i128 = 1 << 40;
                let others: Vec<(VarId, Range)> = env.ranges.iter().filter(|(v, r)| **v != var && r.lo >= -BOUND && r.hi <= BOUND).map(|(v, r)| (*v, *r)).collect();
                for (z, r) in others {
                    env.add_diff(x, Node::V(z), c - r.lo);
                    env.add_diff(Node::V(z), x, r.hi - c);
                }
                let lens: Vec<(VarId, i128)> =
                    self.f.locals.iter().enumerate().filter(|(_, l)| matches!(l.ty, Ty::Slice(_))).map(|(i, _)| (i as VarId, env.min_len.get(&(i as VarId)).copied().unwrap_or(0))).collect();
                for (sl, n) in lens {
                    env.add_diff(x, Node::Len(sl), c - n);
                }
            }
            None => match &init.kind {
                ExprKind::Intrinsic(k @ (Intrinsic::F64Min | Intrinsic::F64Max), args) => {
                    for a in args {
                        // An argument that reads `var` itself is about its
                        // old value (`x = Math.max(x + 1, 10)`).
                        if let Some((Some(n), c)) = lin(a).filter(|(n, _)| *n != Some(x)) {
                            if *k == Intrinsic::F64Min {
                                env.add_diff(x, n, c);
                            } else {
                                env.add_diff(n, x, -c);
                            }
                        }
                    }
                }
                _ => {}
            },
        }
    }

    /// Analyze one iteration from `head`. Returns the environment flowing
    /// back to the head, the exit environment and the rewritten parts.
    fn loop_once(&mut self, cond: &Expr, body: &Block, step: &Block, head: &Env) -> (Env, Env, (Expr, Block, Block)) {
        let mut pre = head.clone();
        self.pre_kill(&mut pre, cond);
        let head = &pre;
        let c = self.boolean(cond, head);
        let mut body_in = self.refine(head, cond, true);
        let mut exit_in = self.refine(head, cond, false);
        for t in self.inout_targets(cond) {
            body_in.kill(t);
            exit_in.kill(t);
        }
        self.loop_stack.push((Env::dead(), Env::dead()));
        let (b2, body_out) = self.block(body, body_in);
        let (brk, cont) = self.loop_stack.pop().unwrap();
        let step_in = body_out.join(&cont);
        self.loop_stack.push((Env::dead(), Env::dead()));
        let (s2, step_out) = self.block(step, step_in);
        let (brk2, cont2) = self.loop_stack.pop().unwrap();
        let exit = exit_in.join(&brk).join(&brk2);
        (step_out.join(&cont2), exit, (c, b2, s2))
    }

    /// Lower the value assigned to `var`, recording whether it has integer form.
    fn define(&mut self, var: VarId, init: &Expr, env: &Env) -> (Expr, Option<Range>) {
        match &init.ty {
            Ty::F64 => {
                let n = self.num(init, env);
                let range = match &n {
                    Num::Int(_, r) => Some(*r),
                    Num::Float(_) => None,
                };
                self.note_def(var, range.is_some());
                let e = if self.retyped.contains(&var) {
                    match n {
                        Num::Int(e, _) => e,
                        // Cannot happen once decisions are fixed, but stay safe.
                        Num::Float(e) => Expr::cast(e, I64, init.span),
                    }
                } else {
                    to_f64(n)
                };
                (e, range)
            }
            _ => {
                self.note_def(var, false);
                let e = self.any(init, env);
                let r = self.int_range(&e, env);
                (e, r)
            }
        }
    }

    fn ret_value(&mut self, e: &Expr, env: &Env) -> Expr {
        match &e.ty {
            Ty::F64 => {
                let n = self.num(e, env);
                match n {
                    Num::Int(x, r) => {
                        self.note_ret(Some(r));
                        if !self.round1 && self.ret_ok { x } else { to_f64(Num::Int(x, r)) }
                    }
                    Num::Float(x) => {
                        self.note_ret(None);
                        x
                    }
                }
            }
            t if *t == Ty::option(Ty::F64) => match self.opt_num(e, env) {
                OptNum::Int(x, r) => {
                    self.note_ret(Some(r));
                    if !self.round1 && self.ret_ok { x } else { opt_to_f64(x, e.span, self) }
                }
                OptNum::Float(x) => {
                    self.note_ret(None);
                    x
                }
            },
            _ => self.any(e, env),
        }
    }

    fn note_ret(&mut self, r: Option<Range>) {
        if !self.round1 {
            return;
        }
        match r {
            Some(r) => self.ret_range = Some(self.ret_range.map_or(r, |o| o.hull(r))),
            None => self.ret_ok = false,
        }
    }

    // ---- expressions ----------------------------------------------------------

    /// Rewrite an f64 expression, finding an integer form if one exists.
    fn num(&mut self, e: &Expr, env: &Env) -> Num {
        let span = e.span;
        match &e.kind {
            ExprKind::Lit(Lit::F64(v)) => {
                let v = *v;
                if v.is_finite() && v.trunc() == v && !(v == 0.0 && v.is_sign_negative()) && v.abs() <= MAX_EXACT as f64 {
                    let i = v as i128;
                    Num::Int(int_lit(i, IntTy::I64, span), Range::point(i))
                } else {
                    Num::Float(e.clone())
                }
            }
            ExprKind::Var(v) => {
                if self.retyped.contains(v) {
                    let r = env.ranges.get(v).copied().unwrap_or(Range { lo: -MAX_EXACT, hi: MAX_EXACT });
                    Num::Int(Expr::var(*v, I64, span), r)
                } else if let Some(r) = env.ranges.get(v).copied() {
                    // Known integral here, but stored as f64 elsewhere: an
                    // exact conversion that cannot trap.
                    Num::Int(Expr::cast(e.clone(), I64, span), r)
                } else {
                    Num::Float(e.clone())
                }
            }
            ExprKind::Cast(inner) if inner.ty.is_int() => {
                let x = self.any(inner, env);
                let t = inner.ty.as_int().unwrap();
                let r = self.int_range(&x, env).unwrap_or(Range::of_ty(t));
                match r.exact() {
                    Some(r) if r.within(IntTy::I64) => Num::Int(widen_to_i64(x, span), r),
                    _ => Num::Float(Expr::cast(x, Ty::F64, span)),
                }
            }
            ExprKind::Intrinsic(Intrinsic::JsToNumber, args) if matches!(args[0].kind, ExprKind::Var(v) if env.some.contains(&v)) => {
                // `ToNumber` of an integer option that holds `Some`.
                let Ty::Option(et) = &args[0].ty else { return Num::Float(self.children(e, env)) };
                let Some(it) = et.as_int() else { return Num::Float(self.children(e, env)) };
                let r = Range::of_ty(it);
                if r.exact().is_none() || !r.within(IntTy::I64) {
                    return Num::Float(self.children(e, env));
                }
                let x = Expr::intrinsic(Intrinsic::Unwrap, vec![args[0].clone()], (**et).clone(), span);
                Num::Int(widen_to_i64(x, span), r)
            }
            ExprKind::Intrinsic(k @ (Intrinsic::F64Min | Intrinsic::F64Max), args) if args.len() == 2 => {
                // Of exact integers (never NaN or -0), JavaScript's min and
                // max are the integer min and max.
                let (na, nb) = (self.num(&args[0], env), self.num(&args[1], env));
                match (na, nb) {
                    (Num::Int(x, rx), Num::Int(y, ry)) => {
                        let is_min = *k == Intrinsic::F64Min;
                        let r = if is_min { Range { lo: rx.lo.min(ry.lo), hi: rx.hi.min(ry.hi) } } else { Range { lo: rx.lo.max(ry.lo), hi: rx.hi.max(ry.hi) } };
                        Num::Int(self.select(x, y, is_min, span), r)
                    }
                    (na, nb) => Num::Float(Expr::intrinsic(*k, vec![to_f64(na), to_f64(nb)], Ty::F64, span)),
                }
            }
            ExprKind::Intrinsic(Intrinsic::JsToNumber, args) => {
                if let ExprKind::Intrinsic(Intrinsic::JsIndex, ia) = &args[0].kind {
                    if let Some((idx, _)) = self.proven_index(&ia[0], &ia[1], env) {
                        let s = self.any(&ia[0], env);
                        let elem_t = args[0].ty.clone();
                        let Ty::Option(et) = elem_t else { unreachable!() };
                        let it = et.as_int().unwrap();
                        let read = Expr::new(ExprKind::Index(Box::new(s), Box::new(idx)), (*et).clone(), span);
                        return Num::Int(widen_to_i64(read, span), Range::of_ty(it));
                    }
                }
                Num::Float(self.children(e, env))
            }
            ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Rem), a, b) => {
                let na = self.num(a, env);
                let nb = self.num(b, env);
                if let (Num::Int(x, ra), Num::Int(y, rb)) = (&na, &nb) {
                    let r = match op {
                        BinOp::Add => Some(Range { lo: ra.lo + rb.lo, hi: ra.hi + rb.hi }),
                        BinOp::Sub => Some(Range { lo: ra.lo - rb.hi, hi: ra.hi - rb.lo }),
                        BinOp::Mul => {
                            // 0 * negative is -0, which has no integer form.
                            let neg_zero = (ra.contains(0) && rb.lo < 0) || (rb.contains(0) && ra.lo < 0);
                            if neg_zero {
                                None
                            } else {
                                let c = [ra.lo * rb.lo, ra.lo * rb.hi, ra.hi * rb.lo, ra.hi * rb.hi];
                                Some(Range { lo: *c.iter().min().unwrap(), hi: *c.iter().max().unwrap() })
                            }
                        }
                        BinOp::Rem => {
                            // A non-negative dividend and a divisor without 0:
                            // fmod equals the truncated integer remainder.
                            if ra.lo >= 0 && rb.lo > 0 {
                                Some(Range { lo: 0, hi: ra.hi.min(rb.hi - 1) })
                            } else if ra.lo >= 0 && rb.hi < 0 {
                                Some(Range { lo: 0, hi: ra.hi.min(-rb.lo - 1) })
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    if let Some(r) = r.and_then(Range::exact) {
                        return Num::Int(Expr::binary(*op, x.clone(), y.clone(), I64, span), r);
                    }
                }
                Num::Float(Expr::binary(*op, to_f64(na), to_f64(nb), Ty::F64, span))
            }
            ExprKind::Binary(op, a, b) => {
                let x = to_f64(self.num(a, env));
                let y = to_f64(self.num(b, env));
                Num::Float(Expr::binary(*op, x, y, Ty::F64, span))
            }
            ExprKind::Unary(UnOp::Neg, a) => match self.num(a, env) {
                Num::Int(x, r) if !r.contains(0) => {
                    Num::Int(Expr::new(ExprKind::Unary(UnOp::Neg, Box::new(x)), I64, span), Range { lo: -r.hi, hi: -r.lo })
                }
                n => Num::Float(Expr::new(ExprKind::Unary(UnOp::Neg, Box::new(to_f64(n))), Ty::F64, span)),
            },
            ExprKind::Cond(c, a, b) => {
                let c2 = self.boolean(c, env);
                let ea = self.refine(env, c, true);
                let eb = self.refine(env, c, false);
                let na = self.num(a, &ea);
                let nb = self.num(b, &eb);
                match (na, nb) {
                    (Num::Int(x, ra), Num::Int(y, rb)) => {
                        Num::Int(Expr::new(ExprKind::Cond(Box::new(c2), Box::new(x), Box::new(y)), I64, span), ra.hull(rb))
                    }
                    (na, nb) => Num::Float(Expr::new(
                        ExprKind::Cond(Box::new(c2), Box::new(to_f64(na)), Box::new(to_f64(nb))),
                        Ty::F64,
                        span,
                    )),
                }
            }
            ExprKind::Let(v, init, body) => {
                let (init2, range) = self.define(*v, init, env);
                let mut env2 = env.clone();
                env2.kill(*v);
                if let Some(r) = range {
                    env2.ranges.insert(*v, r);
                }
                match self.num(body, &env2) {
                    Num::Int(b, r) => Num::Int(Expr::new(ExprKind::Let(*v, Box::new(init2), Box::new(b)), I64, span), r),
                    Num::Float(b) => Num::Float(Expr::new(ExprKind::Let(*v, Box::new(init2), Box::new(b)), Ty::F64, span)),
                }
            }
            ExprKind::Intrinsic(k @ (Intrinsic::F64Floor | Intrinsic::F64Trunc), args) => match self.num(&args[0], env) {
                Num::Int(x, r) => Num::Int(x, r),
                n => Num::Float(Expr::intrinsic(*k, vec![to_f64(n)], Ty::F64, span)),
            },
            ExprKind::Call(fid, args) => {
                let call = self.call(*fid, args, env, span);
                match self.ret_ranges.get(fid) {
                    Some(r) if call.ty == I64 => Num::Int(call, *r),
                    _ => Num::Float(call),
                }
            }
            ExprKind::Intrinsic(Intrinsic::Unwrap, args) if args[0].ty == Ty::option(Ty::F64) => {
                match self.opt_num(&args[0], env) {
                    OptNum::Int(x, r) => Num::Int(Expr::intrinsic(Intrinsic::Unwrap, vec![x], I64, span), r),
                    OptNum::Float(x) => Num::Float(Expr::intrinsic(Intrinsic::Unwrap, vec![x], Ty::F64, span)),
                }
            }
            _ => Num::Float(self.children(e, env)),
        }
    }

    /// `min(x, y)` or `max(x, y)` of i64 expressions, each evaluated once.
    fn select(&mut self, x: Expr, y: Expr, is_min: bool, span: Span) -> Expr {
        let simple = |e: &Expr| matches!(e.kind, ExprKind::Var(_) | ExprKind::Lit(_)) || matches!(&e.kind, ExprKind::Cast(i) if matches!(i.kind, ExprKind::Var(_) | ExprKind::Len(_)));
        let pick = |x: Expr, y: Expr| {
            let op = if is_min { BinOp::Le } else { BinOp::Ge };
            let c = Expr::binary(op, x.clone(), y.clone(), Ty::Bool, span);
            Expr::new(ExprKind::Cond(Box::new(c), Box::new(x), Box::new(y)), I64, span)
        };
        if (simple(&x) && simple(&y)) || !self.rewriting {
            return pick(x, y);
        }
        let temp = |lw: &mut Self| {
            let v = (lw.f.locals.len() + lw.extra_locals.len()) as VarId;
            lw.extra_locals.push(Local { name: format!("$m{v}"), ty: I64, mutable: false, span });
            v
        };
        let (tx, ty) = (temp(self), temp(self));
        let body = pick(Expr::var(tx, I64, span), Expr::var(ty, I64, span));
        let inner = Expr::new(ExprKind::Let(ty, Box::new(y), Box::new(body)), I64, span);
        Expr::new(ExprKind::Let(tx, Box::new(x), Box::new(inner)), I64, span)
    }

    /// An exact integer comparison for `n / d OP c` or `x OP c` with exact
    /// integers `n`, `d`, `x` and a double constant `c` that is not an
    /// integer (see `ratio`). `None` when the pattern does not apply.
    fn exact_compare(&mut self, op: BinOp, a: &Expr, b: &Expr, env: &Env) -> Option<Expr> {
        use crate::ratio::{Cmp, quotient_vs_const};
        let cmp = match op {
            BinOp::Lt => Cmp::Lt,
            BinOp::Le => Cmp::Le,
            BinOp::Gt => Cmp::Gt,
            BinOp::Ge => Cmp::Ge,
            _ => return None,
        };
        // Constant on the right.
        let (cmp, lhs, c) = match (&a.kind, &b.kind) {
            (_, ExprKind::Lit(Lit::F64(c))) => (cmp, a, *c),
            (ExprKind::Lit(Lit::F64(c)), _) => (cmp.flip(), b, *c),
            _ => return None,
        };
        let (n, d) = match &lhs.kind {
            ExprKind::Binary(BinOp::Div, n, d) => (&**n, Some(&**d)),
            _ if c.fract() != 0.0 && c.is_finite() => (lhs, None),
            _ => return None,
        };
        // Probe without rewriting (no reports or temporaries) first.
        let was = self.rewriting;
        self.rewriting = false;
        let nr = self.range_of(n, env);
        let dr = match d {
            Some(d) => self.range_of(d, env),
            None => Some(Range::point(1)),
        };
        self.rewriting = was;
        let (nr, dr) = (nr?, dr?);
        // A negative divisor: n / d = (-n) / (-d).
        let (neg, dr) = if dr.lo >= 1 {
            (false, dr)
        } else if dr.hi <= -1 {
            (true, Range { lo: -dr.hi, hi: -dr.lo })
        } else {
            return None;
        };
        let nr2 = if neg { Range { lo: -nr.hi, hi: -nr.lo } } else { nr };
        let (p, q, op2) = quotient_vs_const(nr2, dr, cmp, c)?;
        // The products must not overflow i64.
        let fits = |r: Range, k: i128| {
            let m = r.lo.abs().max(r.hi.abs()).checked_mul(k.abs());
            m.is_some_and(|m| m < (1i128 << 62))
        };
        if !fits(nr2, q) || !fits(dr, p) {
            return None;
        }
        let span = lhs.span;
        let Num::Int(mut x, _) = self.num(n, env) else { return None };
        let mut y = match d {
            Some(d) => {
                let Num::Int(y, _) = self.num(d, env) else { return None };
                y
            }
            None => int_lit(1, IntTy::I64, span),
        };
        if neg {
            x = Expr::new(ExprKind::Unary(UnOp::Neg, Box::new(x)), I64, span);
            y = Expr::new(ExprKind::Unary(UnOp::Neg, Box::new(y)), I64, span);
        }
        let scale = |e: Expr, k: i128| if k == 1 { e } else { Expr::binary(BinOp::Mul, int_lit(k, IntTy::I64, span), e, I64, span) };
        let left = scale(x, q);
        let right = if d.is_none() { int_lit(p, IntTy::I64, span) } else { scale(y, p) };
        let op = match op2 {
            Cmp::Lt => BinOp::Lt,
            Cmp::Le => BinOp::Le,
            Cmp::Gt => BinOp::Gt,
            Cmp::Ge => BinOp::Ge,
        };
        Some(Expr::binary(op, left, right, Ty::Bool, span))
    }

    fn children(&mut self, e: &Expr, env: &Env) -> Expr {
        let mut e2 = e.clone();
        map_children(&mut e2, &mut |c| self.any(c, env));
        e2
    }

    fn opt_num(&mut self, e: &Expr, env: &Env) -> OptNum {
        let span = e.span;
        match &e.kind {
            ExprKind::Some(a) => match self.num(a, env) {
                Num::Int(x, r) => OptNum::Int(Expr::new(ExprKind::Some(Box::new(x)), opt_i64(), span), r),
                n => OptNum::Float(Expr::new(ExprKind::Some(Box::new(to_f64(n))), e.ty.clone(), span)),
            },
            ExprKind::None => OptNum::Int(Expr::new(ExprKind::None, opt_i64(), span), Range::point(0)).merge_none(),
            ExprKind::Cond(c, a, b) => {
                let c2 = self.boolean(c, env);
                let ea = self.refine(env, c, true);
                let eb = self.refine(env, c, false);
                let na = self.opt_num(a, &ea);
                let nb = self.opt_num(b, &eb);
                match (na, nb) {
                    (OptNum::Int(x, ra), OptNum::Int(y, rb)) => OptNum::Int(
                        Expr::new(ExprKind::Cond(Box::new(c2), Box::new(x), Box::new(y)), opt_i64(), span),
                        hull_opt(ra, rb),
                    ),
                    (na, nb) => {
                        let x = na.into_f64(span, self);
                        let y = nb.into_f64(span, self);
                        OptNum::Float(Expr::new(ExprKind::Cond(Box::new(c2), Box::new(x), Box::new(y)), e.ty.clone(), span))
                    }
                }
            }
            ExprKind::Let(v, init, body) => {
                let (init2, range) = self.define(*v, init, env);
                let mut env2 = env.clone();
                env2.kill(*v);
                if let Some(r) = range {
                    env2.ranges.insert(*v, r);
                }
                match self.opt_num(body, &env2) {
                    OptNum::Int(b, r) => {
                        OptNum::Int(Expr::new(ExprKind::Let(*v, Box::new(init2), Box::new(b)), opt_i64(), span), r)
                    }
                    OptNum::Float(b) => {
                        OptNum::Float(Expr::new(ExprKind::Let(*v, Box::new(init2), Box::new(b)), e.ty.clone(), span))
                    }
                }
            }
            ExprKind::Call(fid, args) => {
                let call = self.call(*fid, args, env, span);
                match self.ret_ranges.get(fid) {
                    Some(r) if call.ty == opt_i64() => OptNum::Int(call, *r),
                    _ => OptNum::Float(call),
                }
            }
            _ => OptNum::Float(self.children(e, env)),
        }
    }

    fn call(&mut self, fid: FnId, args: &[Expr], env: &Env, span: Span) -> Expr {
        let callee = &self.lowered.functions[fid as usize];
        let ptys = callee.param_tys();
        let spec = self.facts.get(&fid).cloned().unwrap_or_default();
        let mut args2 = vec![];
        for (i, a) in args.iter().enumerate() {
            if a.ty == Ty::F64 {
                let n = self.num(a, env);
                // A call the analysis finds unreachable (a dead branch of
                // `c ? a : b`, say) records no observation: under the
                // assumed facts it never runs (see `lower_fixpoint`).
                if self.round1 && env.reachable {
                    self.obs.push((fid, i, match &n { Num::Int(_, r) => Some(*r), Num::Float(_) => None }));
                }
                if spec.get(i).copied().flatten().is_some() || ptys.get(i) == Some(&I64) {
                    // The callee takes an integer here.
                    args2.push(match n {
                        Num::Int(x, _) => x,
                        Num::Float(x) => Expr::cast(x, I64, span),
                    });
                } else {
                    args2.push(to_f64(n));
                }
            } else {
                args2.push(self.any(a, env));
            }
        }
        let ret = if fid == self.fid { self.f.ret.clone() } else { callee.ret.clone() };
        Expr::new(ExprKind::Call(fid, args2), ret, span)
    }

    /// Rewrite a boolean expression.
    fn boolean(&mut self, e: &Expr, env: &Env) -> Expr {
        self.any(e, env)
    }

    /// Rewrite any expression, keeping its type unless it is f64-typed and
    /// gains an integer form at a use that expects f64 (then cast back).
    fn any(&mut self, e: &Expr, env: &Env) -> Expr {
        let span = e.span;
        match &e.kind {
            _ if e.ty == Ty::F64 => to_f64(self.num(e, env)),
            _ if e.ty == Ty::option(Ty::F64) && !matches!(e.kind, ExprKind::Var(_)) => {
                let o = self.opt_num(e, env);
                o.into_f64(span, self)
            }
            ExprKind::Binary(op, a, b) if op.is_comparison() && a.ty == Ty::F64 => {
                if let Some(x) = self.exact_compare(*op, a, b, env) {
                    return x;
                }
                let na = self.num(a, env);
                let nb = self.num(b, env);
                match (na, nb) {
                    (Num::Int(x, _), Num::Int(y, _)) => Expr::binary(*op, x, y, Ty::Bool, span),
                    (na, nb) => Expr::binary(*op, to_f64(na), to_f64(nb), Ty::Bool, span),
                }
            }
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
                let a2 = self.any(a, env);
                let eb = self.refine(env, a, *op == BinOp::And);
                let b2 = self.any(b, &eb);
                Expr::binary(*op, a2, b2, Ty::Bool, span)
            }
            ExprKind::Intrinsic(k @ (Intrinsic::JsToInt32 | Intrinsic::JsToUint32), args) => {
                let t = e.ty.as_int().unwrap();
                match self.num(&args[0], env) {
                    Num::Int(x, r) if r.within(t) => narrow(x, t, span),
                    n => Expr::intrinsic(*k, vec![to_f64(n)], e.ty.clone(), span),
                }
            }
            ExprKind::Intrinsic(Intrinsic::JsToUint8, args) if args[0].ty == Ty::F64 => match self.num(&args[0], env) {
                // Already a byte, or an exact integer modulo 256.
                Num::Int(x, r) if r.within(IntTy::U8) => narrow(x, IntTy::U8, span),
                Num::Int(x, _) | Num::Float(x) => Expr::intrinsic(Intrinsic::JsToUint8, vec![x], e.ty.clone(), span),
            },
            ExprKind::Intrinsic(Intrinsic::JsIndex, args) => {
                if let Some((idx, _)) = self.proven_index(&args[0], &args[1], env) {
                    let s = self.any(&args[0], env);
                    let Ty::Option(et) = &e.ty else { unreachable!() };
                    let read = Expr::new(ExprKind::Index(Box::new(s), Box::new(idx)), (**et).clone(), span);
                    return Expr::new(ExprKind::Some(Box::new(read)), e.ty.clone(), span);
                }
                // A non-negative integer index needs no JS-specific check.
                if let Num::Int(i, r) = self.num(&args[1], env) {
                    if r.lo >= 0 {
                        let s = self.any(&args[0], env);
                        let idx = narrow(i, IntTy::Usize, span);
                        return Expr::new(ExprKind::Get(Box::new(s), Box::new(idx)), e.ty.clone(), span);
                    }
                }
                self.report.bounds_checked += self.rewriting as u32;
                Expr::intrinsic(Intrinsic::JsIndex, args.iter().map(|a| self.any(a, env)).collect(), e.ty.clone(), span)
            }
            ExprKind::Let(v, init, body) => {
                let (init2, range) = self.define(*v, init, env);
                let mut env2 = env.clone();
                env2.kill(*v);
                if let Some(r) = range {
                    env2.ranges.insert(*v, r);
                }
                let b = self.any(body, &env2);
                let ty = b.ty.clone();
                Expr::new(ExprKind::Let(*v, Box::new(init2), Box::new(b)), ty, span)
            }
            ExprKind::Call(fid, args) => {
                let call = self.call(*fid, args, env, span);
                adapt(call, &e.ty, span, self)
            }
            ExprKind::Intrinsic(Intrinsic::IsSome, args) if args[0].ty == Ty::option(Ty::F64) => {
                let x = match self.opt_num(&args[0], env) {
                    OptNum::Int(x, _) | OptNum::Float(x) => x,
                };
                Expr::intrinsic(Intrinsic::IsSome, vec![x], Ty::Bool, span)
            }
            _ => self.children(e, env),
        }
    }

    /// If `s[idx]` is provably in bounds, return the `usize` index expression.
    fn proven_index(&mut self, s: &Expr, idx: &Expr, env: &Env) -> Option<(Expr, Range)> {
        let ExprKind::Var(sv) = s.kind else { return None };
        let n = self.num(idx, env);
        let Num::Int(i, r) = n else { return None };
        if r.lo < 0 {
            return None;
        }
        let min_len = env.min_len.get(&sv).copied().unwrap_or(0);
        let by_const = r.hi < min_len;
        let by_fact = matches!(idx.kind, ExprKind::Var(iv) if env.lt_len.contains(&(iv, sv)));
        // idx = node + c with node - len(s) <= -1 - c.
        let by_diff = matches!(lin(idx), Some((Some(n), c)) if env.diff_bound(n, Node::Len(sv)).is_some_and(|k| k <= -1 - c));
        if by_const || by_fact || by_diff {
            self.report.bounds_proved += self.rewriting as u32;
            Some((narrow(i, IntTy::Usize, idx.span), r))
        } else {
            None
        }
    }

    fn min_len_of(&self, e: &Expr, env: &Env) -> Option<i128> {
        match &e.kind {
            ExprKind::Var(v) => env.min_len.get(v).copied(),
            _ => None,
        }
    }

    /// The range of an integer-typed (already rewritten) expression.
    fn int_range(&self, e: &Expr, env: &Env) -> Option<Range> {
        let t = e.ty.as_int()?;
        let full = Range::of_ty(t);
        let r = match &e.kind {
            ExprKind::Lit(Lit::Int(v)) => Range::point(*v),
            ExprKind::Var(v) => env.ranges.get(v).copied().unwrap_or(full),
            ExprKind::Len(s) => {
                let lo = self.min_len_of(s, env).unwrap_or(0);
                Range { lo, hi: PLATFORM_MAX_LEN }
            }
            ExprKind::Cast(x) => {
                let r = self.int_range(x, env).unwrap_or(full);
                if r.within(t) { r } else { full }
            }
            ExprKind::Index(..) => full,
            ExprKind::Binary(BinOp::BitAnd, a, b) => {
                let ra = self.int_range(a, env).unwrap_or(full);
                let rb = self.int_range(b, env).unwrap_or(full);
                if ra.lo >= 0 || rb.lo >= 0 {
                    let hi = if ra.lo >= 0 && rb.lo >= 0 { ra.hi.min(rb.hi) } else if ra.lo >= 0 { ra.hi } else { rb.hi };
                    Range { lo: 0, hi }
                } else {
                    full
                }
            }
            _ => full,
        };
        Some(r)
    }

    /// Facts that hold when `cond` evaluates to `truth`.
    fn refine(&mut self, env: &Env, cond: &Expr, truth: bool) -> Env {
        if !env.reachable {
            return env.clone();
        }
        let mut out = env.clone();
        // A condition that writes through an in-out argument mixes old and
        // new values of the target: learn nothing from it.
        let targets = self.inout_targets(cond);
        if !targets.is_empty() {
            for t in targets {
                out.kill(t);
            }
            return out;
        }
        match &cond.kind {
            ExprKind::Lit(Lit::Bool(b)) if *b != truth => return Env::dead(),
            ExprKind::Unary(UnOp::Not, a) => return self.refine(env, a, !truth),
            ExprKind::Binary(BinOp::And, a, b) if truth => {
                let e1 = self.refine(env, a, true);
                return self.refine(&e1, b, true);
            }
            ExprKind::Binary(BinOp::Or, a, b) if !truth => {
                let e1 = self.refine(env, a, false);
                return self.refine(&e1, b, false);
            }
            ExprKind::Binary(op, a, b) if op.is_comparison() && (a.ty == Ty::F64 || a.ty.is_int()) => {
                // Only exact integers satisfy trichotomy (NaN does not), so
                // refine only when both sides have integer forms.
                let was = self.rewriting;
                self.rewriting = false;
                let ra = self.range_of(a, env);
                let rb = self.range_of(b, env);
                self.rewriting = was;
                let (Some(ra), Some(rb)) = (ra, rb) else { return out };
                // Normalize to a relation that holds: a REL b.
                let rel = match (op, truth) {
                    (BinOp::Lt, true) | (BinOp::Ge, false) => Rel::Lt,
                    (BinOp::Le, true) | (BinOp::Gt, false) => Rel::Le,
                    (BinOp::Gt, true) | (BinOp::Le, false) => Rel::Gt,
                    (BinOp::Ge, true) | (BinOp::Lt, false) => Rel::Ge,
                    (BinOp::Eq, true) | (BinOp::Ne, false) => Rel::Eq,
                    (BinOp::Ne, true) | (BinOp::Eq, false) => {
                        // `a != k` only trims a range that ends at `k`.
                        let trim = |r: Range, k: Range| -> (Option<i128>, Option<i128>) {
                            if k.lo != k.hi {
                                (None, None)
                            } else {
                                (Some(r.lo + (r.lo == k.lo) as i128), Some(r.hi - (r.hi == k.lo) as i128))
                            }
                        };
                        let (alo, ahi) = trim(ra, rb);
                        let (blo, bhi) = trim(rb, ra);
                        self.constrain(&mut out, a, alo, ahi);
                        self.constrain(&mut out, b, blo, bhi);
                        out.tighten();
                        return out;
                    }
                    _ => return out,
                };
                // Bounds for each side.
                let (a_lo, a_hi, b_lo, b_hi) = match rel {
                    Rel::Lt => (None, Some(rb.hi - 1), Some(ra.lo + 1), None),
                    Rel::Le => (None, Some(rb.hi), Some(ra.lo), None),
                    Rel::Gt => (Some(rb.lo + 1), None, None, Some(ra.hi - 1)),
                    Rel::Ge => (Some(rb.lo), None, None, Some(ra.hi)),
                    Rel::Eq => (Some(rb.lo), Some(rb.hi), Some(ra.lo), Some(ra.hi)),
                };
                self.constrain(&mut out, a, a_lo, a_hi);
                self.constrain(&mut out, b, b_lo, b_hi);
                if let (Some((Some(na), ca)), Some((Some(nb), cb))) = (lin(a), lin(b)) {
                    match rel {
                        Rel::Lt => out.add_diff(na, nb, cb - ca - 1),
                        Rel::Le => out.add_diff(na, nb, cb - ca),
                        Rel::Gt => out.add_diff(nb, na, ca - cb - 1),
                        Rel::Ge => out.add_diff(nb, na, ca - cb),
                        Rel::Eq => {
                            out.add_diff(na, nb, cb - ca);
                            out.add_diff(nb, na, ca - cb);
                        }
                    }
                    out.tighten();
                    if !out.reachable {
                        return out;
                    }
                }
                // i < len(s)
                if let (Some(iv), Some(sv)) = (var_of(a), len_var_of(b)) {
                    if rel == Rel::Lt {
                        out.lt_len.insert((iv, sv));
                    }
                }
                if let (Some(sv), Some(iv)) = (len_var_of(a), var_of(b)) {
                    if rel == Rel::Gt {
                        out.lt_len.insert((iv, sv));
                    }
                }
                if out.ranges.values().any(|r| r.lo > r.hi) || out.min_len.values().any(|&n| n > MAX_LEN) {
                    return Env::dead();
                }
            }
            _ => {}
        }
        out
    }

    fn range_of(&mut self, e: &Expr, env: &Env) -> Option<Range> {
        if e.ty == Ty::F64 {
            match self.num(e, env) {
                Num::Int(_, r) => Some(r),
                Num::Float(_) => None,
            }
        } else {
            self.int_range(e, env)
        }
    }

    fn constrain(&self, env: &mut Env, e: &Expr, lo: Option<i128>, hi: Option<i128>) {
        // `x + c` / `x - c` with a constant: the bound moves to `x`. This is
        // exact because the caller only refines when both sides have exact
        // integer ranges.
        if let ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), x, c) = &e.kind {
            if let Some(k) = const_int(c) {
                let k = if *op == BinOp::Add { k } else { -k };
                return self.constrain(env, x, lo.map(|l| l - k), hi.map(|h| h - k));
            }
            if *op == BinOp::Add {
                if let Some(k) = const_int(x) {
                    return self.constrain(env, c, lo.map(|l| l - k), hi.map(|h| h - k));
                }
            }
        }
        if let Some(v) = var_of(e) {
            if let Some(r) = env.ranges.get_mut(&v) {
                if let Some(lo) = lo {
                    r.lo = r.lo.max(lo);
                }
                if let Some(hi) = hi {
                    r.hi = r.hi.min(hi);
                }
            }
        }
        if let Some(sv) = len_var_of(e) {
            if let Some(lo) = lo {
                let cur = env.min_len.get(&sv).copied().unwrap_or(0);
                env.min_len.insert(sv, cur.max(lo));
            }
        }
    }
}

/// `e` as `node + c` (or a constant `c`), for a value that is an exact
/// integer: locals, slice lengths, literals, conversions (which keep an
/// exact integer's value or trap) and `+`/`-` of a constant.
fn lin(e: &Expr) -> Option<(Option<Node>, i128)> {
    match &e.kind {
        ExprKind::Var(v) if matches!(e.ty, Ty::F64 | Ty::Int(_)) => Some((Some(Node::V(*v)), 0)),
        ExprKind::Len(s) => var_of(s).map(|v| (Some(Node::Len(v)), 0)),
        ExprKind::Cast(x) if matches!(x.ty, Ty::F64 | Ty::Int(_)) => lin(x),
        ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), x, y) => {
            let (lx, ly) = (lin(x)?, lin(y)?);
            match (op, lx, ly) {
                (BinOp::Add, (n, a), (None, b)) | (BinOp::Add, (None, b), (n, a)) => Some((n, a.checked_add(b)?)),
                (BinOp::Sub, (n, a), (None, b)) => Some((n, a.checked_sub(b)?)),
                _ => None,
            }
        }
        _ => const_int(e).map(|c| (None, c)),
    }
}

/// The local at the root of a place expression (`x`, `x.f.g`).
fn place_root(e: &Expr) -> Option<VarId> {
    match &e.kind {
        ExprKind::Var(v) => Some(*v),
        ExprKind::Field(b, _) => place_root(b),
        _ => None,
    }
}

/// An integral literal (f64 or integer), as an exact integer.
fn const_int(e: &Expr) -> Option<i128> {
    match e.kind {
        ExprKind::Lit(Lit::Int(v)) => Some(v),
        ExprKind::Lit(Lit::F64(f)) if f.is_finite() && f.trunc() == f && f.abs() <= MAX_EXACT as f64 => Some(f as i128),
        ExprKind::Cast(ref a) => const_int(a),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rel {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

fn var_of(e: &Expr) -> Option<VarId> {
    match &e.kind {
        ExprKind::Var(v) => Some(*v),
        _ => None,
    }
}

/// `len(s)` or `len(s) as T`, for a local `s`.
fn len_var_of(e: &Expr) -> Option<VarId> {
    match &e.kind {
        ExprKind::Len(s) => var_of(s),
        ExprKind::Cast(x) => len_var_of(x),
        _ => None,
    }
}

fn hull_opt(a: Range, b: Range) -> Range {
    a.hull(b)
}

impl OptNum {
    /// `None` contributes no value range; mark it so the hull ignores it.
    fn merge_none(self) -> OptNum {
        match self {
            OptNum::Int(e, _) => OptNum::Int(e, Range { lo: i128::MAX / 4, hi: i128::MIN / 4 }),
            o => o,
        }
    }
    fn into_f64(self, span: Span, lw: &mut Lowerer) -> Expr {
        match self {
            OptNum::Int(x, _) => opt_to_f64(x, span, lw),
            OptNum::Float(x) => x,
        }
    }
}

impl Range {
    fn is_empty(self) -> bool {
        self.lo > self.hi
    }
}

fn to_f64(n: Num) -> Expr {
    match n {
        Num::Int(x, _) => {
            let span = x.span;
            if let ExprKind::Lit(Lit::Int(v)) = x.kind {
                return Expr::lit_f64(v as f64, span);
            }
            Expr::cast(x, Ty::F64, span)
        }
        Num::Float(x) => x,
    }
}

/// `Option<i64>` to `Option<f64>`.
fn opt_to_f64(x: Expr, span: Span, lw: &mut Lowerer) -> Expr {
    if let ExprKind::None = x.kind {
        return Expr::new(ExprKind::None, Ty::option(Ty::F64), span);
    }
    if let ExprKind::Some(inner) = x.kind {
        return Expr::new(ExprKind::Some(Box::new(Expr::cast(*inner, Ty::F64, span))), Ty::option(Ty::F64), span);
    }
    let v = (lw.f.locals.len() + lw.extra_locals.len()) as VarId;
    lw.extra_locals.push(Local { name: format!("$n{v}"), ty: opt_i64(), mutable: false, span });
    let r = Expr::var(v, opt_i64(), span);
    let is_some = Expr::intrinsic(Intrinsic::IsSome, vec![r.clone()], Ty::Bool, span);
    let val = Expr::cast(Expr::intrinsic(Intrinsic::Unwrap, vec![r], I64, span), Ty::F64, span);
    let some = Expr::new(ExprKind::Some(Box::new(val)), Ty::option(Ty::F64), span);
    let none = Expr::new(ExprKind::None, Ty::option(Ty::F64), span);
    let c = Expr::new(ExprKind::Cond(Box::new(is_some), Box::new(some), Box::new(none)), Ty::option(Ty::F64), span);
    Expr::new(ExprKind::Let(v, Box::new(x), Box::new(c)), Ty::option(Ty::F64), span)
}

/// Adapt a call whose callee was retyped to the type the context expects.
fn adapt(call: Expr, want: &Ty, span: Span, lw: &mut Lowerer) -> Expr {
    if &call.ty == want {
        return call;
    }
    match (&call.ty, want) {
        (Ty::Int(IntTy::I64), Ty::F64) => Expr::cast(call, Ty::F64, span),
        (t, w) if *t == opt_i64() && *w == Ty::option(Ty::F64) => opt_to_f64(call, span, lw),
        _ => call,
    }
}

/// After all functions are lowered, recursive call sites may still expect
/// the old signature. Insert conversions where types disagree.
fn adapt_calls_block(m: &Module, b: &mut Block) {
    for s in b.iter_mut() {
        match &mut s.kind {
            StmtKind::Let { init: e, .. }
            | StmtKind::Assign { value: e, .. }
            | StmtKind::AssignField { value: e, .. }
            | StmtKind::Expr(e) => adapt_calls_expr(m, e),
            StmtKind::Return(Some(e)) => adapt_calls_expr(m, e),
            StmtKind::JsStore { slice, index, value } => {
                adapt_calls_expr(m, slice);
                adapt_calls_expr(m, index);
                adapt_calls_expr(m, value);
            }
            StmtKind::If { cond, then_, else_ } => {
                adapt_calls_expr(m, cond);
                adapt_calls_block(m, then_);
                adapt_calls_block(m, else_);
            }
            StmtKind::While { cond, body, step, .. } => {
                adapt_calls_expr(m, cond);
                adapt_calls_block(m, body);
                adapt_calls_block(m, step);
            }
            _ => {}
        }
    }
}

fn adapt_calls_expr(m: &Module, e: &mut Expr) {
    map_children_mut(e, &mut |c| adapt_calls_expr(m, c));
    if let ExprKind::Call(fid, _) = &e.kind {
        let ret = m.functions[*fid as usize].ret.clone();
        if ret != e.ty && ret == I64 && e.ty == Ty::F64 {
            let span = e.span;
            let mut call = e.clone();
            call.ty = ret;
            *e = Expr::cast(call, Ty::F64, span);
        }
    }
}

/// Widen an integer expression to i64 (always exact for our ranges).
fn widen_to_i64(x: Expr, span: Span) -> Expr {
    if x.ty == I64 {
        return x;
    }
    if let ExprKind::Lit(Lit::Int(v)) = x.kind {
        return int_lit(v, IntTy::I64, span);
    }
    Expr::cast(x, I64, span)
}

/// Convert an i64 expression whose range fits `t` to `t`, removing a
/// widening cast when possible.
fn narrow(x: Expr, t: IntTy, span: Span) -> Expr {
    if x.ty == Ty::Int(t) {
        return x;
    }
    if let ExprKind::Lit(Lit::Int(v)) = x.kind {
        return int_lit(v, t, span);
    }
    if let ExprKind::Cast(inner) = &x.kind {
        if let Some(it) = inner.ty.as_int() {
            if it == t {
                return (**inner).clone();
            }
            // inner -> i64 -> t where inner fits in t: cast directly.
            if Range::of_ty(it).within(t) {
                return Expr::cast((**inner).clone(), Ty::Int(t), span);
            }
        }
    }
    Expr::cast(x, Ty::Int(t), span)
}

fn map_children(e: &mut Expr, f: &mut dyn FnMut(&Expr) -> Expr) {
    map_children_mut(e, &mut |c| *c = f(c));
}

fn map_children_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    match &mut e.kind {
        ExprKind::Lit(_) | ExprKind::Var(_) | ExprKind::None | ExprKind::Result | ExprKind::Old(_) => {}
        ExprKind::Unary(_, a) | ExprKind::Len(a) | ExprKind::Cast(a) | ExprKind::Some(a) | ExprKind::Field(a, _) => f(a),
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) | ExprKind::Get(a, b) | ExprKind::Let(_, a, b) => {
            f(a);
            f(b);
        }
        ExprKind::Cond(a, b, c) => {
            f(a);
            f(b);
            f(c);
        }
        ExprKind::Call(_, args) | ExprKind::Intrinsic(_, args) | ExprKind::StructLit(_, args) => {
            for a in args {
                f(a);
            }
        }
    }
}

#[allow(dead_code)]
fn unused(r: Range) -> bool {
    r.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(v: &[Option<(i128, i128)>]) -> ParamFacts {
        HashMap::from([(0, v.iter().map(|r| r.map(|(lo, hi)| Range { lo, hi })).collect())])
    }

    #[test]
    fn a_post_fixpoint_is_containment() {
        let a = facts(&[Some((0, 10)), None]);
        assert!(covers(&a, &facts(&[Some((0, 10)), None])));
        assert!(covers(&a, &facts(&[Some((2, 3)), Some((1, 1))])), "tighter, and a parameter assumed nothing about");
        assert!(!covers(&a, &facts(&[Some((-1, 3)), None])), "a call passes -1");
        assert!(!covers(&a, &facts(&[None, None])), "a call passes a non-integer");
        assert!(!covers(&a, &HashMap::new()), "no call observed");
    }

    #[test]
    fn narrowing_jumps_only_bounds_that_keep_moving() {
        let p = PLATFORM_MAX_LEN;
        let prev = facts(&[Some((-p, p))]);
        let a = facts(&[Some((-p + 1, p))]);
        // No earlier step: the observation itself.
        assert_eq!(narrow_facts(&a, &facts(&[Some((-p + 2, p))]), None), facts(&[Some((-p + 2, p))]));
        // The lower bound rose twice: it jumps to the next threshold.
        assert_eq!(narrow_facts(&a, &facts(&[Some((-p + 2, p))]), Some(&prev)), facts(&[Some((-(1 << 31), p))]));
        // Never past the upper bound.
        let a = facts(&[Some((2, 7))]);
        assert_eq!(narrow_facts(&a, &facts(&[Some((3, 7))]), Some(&facts(&[Some((1, 7))]))), facts(&[Some((3, 7))]));
        // The upper bound fell twice: it jumps down.
        let a = facts(&[Some((0, 999))]);
        assert_eq!(narrow_facts(&a, &facts(&[Some((0, 998))]), Some(&facts(&[Some((0, 1000))]))), facts(&[Some((0, 255))]));
    }

    #[test]
    fn widening_ends() {
        let p = PLATFORM_MAX_LEN;
        let a = facts(&[Some((-p, p)), Some((0, 5))]);
        // A bound the observations leave jumps outward; one within stays.
        assert_eq!(widen_facts(&a, &facts(&[Some((-p - 1, p)), Some((1, 2))])), facts(&[Some((-MAX_EXACT, p)), Some((0, 5))]));
        // A non-integer observation drops the fact, and a function with no
        // fact left is dropped.
        assert_eq!(widen_facts(&facts(&[Some((0, 5))]), &facts(&[None])), HashMap::new());
        // Parameters assumed nothing about stay so.
        assert_eq!(widen_facts(&facts(&[None, Some((0, 1))]), &facts(&[Some((0, 0)), Some((0, 1))])), facts(&[None, Some((0, 1))]));
    }

    #[test]
    fn stated_bounds_leave_out_the_platform_limit() {
        let p = PLATFORM_MAX_LEN;
        assert_eq!(stated_bounds(Range { lo: 0, hi: p }), (Some(0), None));
        assert_eq!(stated_bounds(Range { lo: -p, hi: p - 1 }), (None, None));
        assert_eq!(stated_bounds(Range { lo: -1, hi: 2 }), (Some(-1), Some(2)));
    }
}
