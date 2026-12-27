//! Effect, allocation and panic analysis over the call graph.
//!
//! Every function gets an inferred effect set (the union of its own
//! operations and its callees'), a static upper bound on heap allocations
//! per call, and for each effect a witness path from the function to the
//! operation that causes it. Declared budgets (`allocations 0`,
//! `effects { .. }`, `panics never`) are checked against these, and a
//! violation names the exact operation and the call path that reaches it.

use std::collections::{BTreeMap, BTreeSet};

use zoni_core::ir::*;
use zoni_core::{Diagnostic, SourceFile, Span, Ty};

/// One step of a witness path.
#[derive(Clone, Debug)]
pub struct Step {
    pub function: String,
    pub span: Span,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bound {
    Finite(u64),
    Unbounded,
}

impl Bound {
    fn add(self, o: Bound) -> Bound {
        match (self, o) {
            (Bound::Finite(a), Bound::Finite(b)) => Bound::Finite(a.saturating_add(b)),
            _ => Bound::Unbounded,
        }
    }
    fn max(self, o: Bound) -> Bound {
        std::cmp::max(self, o)
    }
    pub fn describe(self) -> String {
        match self {
            Bound::Finite(n) => n.to_string(),
            Bound::Unbounded => "unbounded".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FnEffects {
    pub name: String,
    /// Witness path to an allocation, if any is reachable.
    pub alloc: Option<Vec<Step>>,
    /// Witness path to a reachable trap, if any.
    pub panic: Option<Vec<Step>>,
    /// Byte-array parameters (by index) a call may write to, each with a
    /// witness path to a write.
    pub mutates: BTreeMap<usize, Vec<Step>>,
    pub alloc_bound: Bound,
    /// Trap sites discharged locally, with the reason.
    pub discharged: Vec<(Span, String)>,
}

impl FnEffects {
    pub fn effects(&self) -> BTreeSet<Effect> {
        let mut s = BTreeSet::new();
        if self.alloc.is_some() {
            s.insert(Effect::Alloc);
        }
        if self.panic.is_some() {
            s.insert(Effect::Panic);
        }
        s.extend(self.mutates.keys().map(|&i| Effect::Mutate(i as u32)));
        s
    }
}

/// A direct effect site in one function's body.
struct Site {
    effect: Effect,
    span: Span,
    label: String,
}

pub fn analyze(m: &Module) -> Vec<FnEffects> {
    let n = m.functions.len();
    let mut direct: Vec<Vec<Site>> = vec![];
    let mut calls: Vec<Vec<(FnId, Span)>> = vec![];
    let mut discharged = vec![];
    for f in &m.functions {
        let mut c = Collector { f, sites: vec![], calls: vec![], discharged: vec![], guards: vec![] };
        c.block(&f.body);
        direct.push(c.sites);
        calls.push(c.calls);
        discharged.push(c.discharged);
    }
    // The call-depth limit is a trap too (SPEC.md): a call that can recur,
    // or a call chain as long as the limit, can reach it.
    let reach = reachability(&calls);
    let chain = chain_lengths(&calls, &reach);
    for i in 0..n {
        if let Some(&(_, span)) = calls[i].iter().find(|&&(g, _)| reach[g as usize].contains(&i)) {
            let label = format!("a recursive call can exceed the call-depth limit ({} calls)", zoni_core::MAX_CALL_DEPTH);
            direct[i].push(Site { effect: Effect::Panic, span, label });
        } else if chain[i] >= zoni_core::MAX_CALL_DEPTH as usize {
            let span = m.functions[i].span;
            direct[i].push(Site { effect: Effect::Panic, span, label: "its call chain can reach the call-depth limit".into() });
        }
    }
    let mut out: Vec<FnEffects> = m
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let first = |e: Effect| {
                direct[i].iter().find(|s| s.effect == e).map(|s| vec![Step { function: f.name.clone(), span: s.span, label: s.label.clone() }])
            };
            FnEffects {
                name: f.name.clone(),
                alloc: first(Effect::Alloc),
                panic: first(Effect::Panic),
                mutates: BTreeMap::new(),
                alloc_bound: Bound::Finite(0),
                discharged: std::mem::take(&mut discharged[i]),
            }
        })
        .collect();
    // Propagate along calls to a fixpoint, keeping the first witness found.
    loop {
        let mut changed = false;
        for i in 0..n {
            for &(callee, span) in &calls[i] {
                let ce = out[callee as usize].clone();
                let step = Step {
                    function: m.functions[i].name.clone(),
                    span,
                    label: format!("calls `{}`", m.functions[callee as usize].name),
                };
                if out[i].alloc.is_none() {
                    if let Some(p) = &ce.alloc {
                        let mut path = vec![step.clone()];
                        path.extend(p.iter().cloned());
                        out[i].alloc = Some(path);
                        changed = true;
                    }
                }
                if out[i].panic.is_none() {
                    if let Some(p) = &ce.panic {
                        let mut path = vec![step.clone()];
                        path.extend(p.iter().cloned());
                        out[i].panic = Some(path);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    mutation_witnesses(m, &mut out);
    let mut memo: Vec<Option<Bound>> = vec![None; n];
    for i in 0..n {
        let mut visiting = vec![false; n];
        out[i].alloc_bound = alloc_bound(m, i as FnId, &mut memo, &mut visiting);
    }
    out
}

/// `written_params`, with a witness for each: the store, or the call that
/// leads to one.
fn mutation_witnesses(m: &Module, out: &mut [FnEffects]) {
    let written = written_params(m);
    if written.iter().all(|w| w.is_empty()) {
        return;
    }
    let roots: Vec<_> = m.functions.iter().map(|f| view_roots(m, f)).collect();
    // First the stores themselves, then calls whose callee has a witness,
    // until every written parameter has one.
    for (i, f) in m.functions.iter().enumerate() {
        walk_block_stmts(&f.body, &mut |s| {
            if let StmtKind::JsStore { slice, .. } = &s.kind {
                for r in expr_roots(m, slice, &roots[i]) {
                    let label = format!("writes to an element of `{}`", f.local(f.params[r]).name);
                    out[i].mutates.entry(r).or_insert_with(|| vec![Step { function: f.name.clone(), span: s.span, label }]);
                }
            }
        });
    }
    loop {
        let mut changed = false;
        for (i, f) in m.functions.iter().enumerate() {
            walk_block_exprs(&f.body, &mut |e| {
                let ExprKind::Call(g, args) = &e.kind else { return };
                let callee = out[*g as usize].mutates.clone();
                for (j, path) in callee {
                    for r in args.get(j).map(|a| expr_roots(m, a, &roots[i])).unwrap_or_default() {
                        out[i].mutates.entry(r).or_insert_with(|| {
                            changed = true;
                            let mut p = vec![Step { function: f.name.clone(), span: e.span, label: format!("calls `{}`", m.functions[*g as usize].name) }];
                            p.extend(path.iter().cloned());
                            p
                        });
                    }
                }
            });
        }
        if !changed {
            break;
        }
    }
    debug_assert!(out.iter().zip(&written).all(|(o, w)| o.mutates.keys().copied().eq(w.iter().copied())));
}

/// For each function, the functions its calls can reach (itself only
/// through a cycle).
fn reachability(calls: &[Vec<(FnId, Span)>]) -> Vec<BTreeSet<usize>> {
    (0..calls.len())
        .map(|i| {
            let mut seen = BTreeSet::new();
            let mut work: Vec<usize> = calls[i].iter().map(|&(g, _)| g as usize).collect();
            while let Some(g) = work.pop() {
                if seen.insert(g) {
                    work.extend(calls[g].iter().map(|&(h, _)| h as usize));
                }
            }
            seen
        })
        .collect()
}

/// The most frames a call of each function can stack, counting itself;
/// `usize::MAX` if it can reach a cycle.
fn chain_lengths(calls: &[Vec<(FnId, Span)>], reach: &[BTreeSet<usize>]) -> Vec<usize> {
    fn go(i: usize, calls: &[Vec<(FnId, Span)>], reach: &[BTreeSet<usize>], memo: &mut Vec<Option<usize>>) -> usize {
        if let Some(v) = memo[i] {
            return v;
        }
        let v = if reach[i].contains(&i) || reach[i].iter().any(|&g| reach[g].contains(&g)) {
            usize::MAX
        } else {
            1 + calls[i].iter().map(|&(g, _)| go(g as usize, calls, reach, memo)).max().unwrap_or(0)
        };
        memo[i] = Some(v);
        v
    }
    let mut memo = vec![None; calls.len()];
    (0..calls.len()).map(|i| go(i, calls, reach, &mut memo)).collect()
}

/// Functions from which a call can reach the call-depth limit: they can
/// recur, or call something that can, or their call chains are as long as
/// the limit. No proof covers that trap.
pub fn depth_can_trap(m: &Module) -> Vec<bool> {
    let calls: Vec<Vec<(FnId, Span)>> = m
        .functions
        .iter()
        .map(|f| {
            let mut c = Collector { f, sites: vec![], calls: vec![], discharged: vec![], guards: vec![] };
            c.block(&f.body);
            c.calls
        })
        .collect();
    let reach = reachability(&calls);
    chain_lengths(&calls, &reach).into_iter().map(|l| l >= zoni_core::MAX_CALL_DEPTH as usize).collect()
}

fn alloc_bound(m: &Module, f: FnId, memo: &mut Vec<Option<Bound>>, visiting: &mut Vec<bool>) -> Bound {
    if let Some(b) = memo[f as usize] {
        return b;
    }
    if visiting[f as usize] {
        // Recursion: count it as unbounded unless the cycle never allocates,
        // which the caller checks through the effect set.
        return Bound::Unbounded;
    }
    visiting[f as usize] = true;
    let b = block_bound(m, &m.functions[f as usize].body, memo, visiting);
    visiting[f as usize] = false;
    memo[f as usize] = Some(b);
    b
}

fn block_bound(m: &Module, b: &Block, memo: &mut Vec<Option<Bound>>, visiting: &mut Vec<bool>) -> Bound {
    let mut total = Bound::Finite(0);
    for s in b {
        let x = match &s.kind {
            StmtKind::Let { init: e, .. }
            | StmtKind::Assign { value: e, .. }
            | StmtKind::AssignField { value: e, .. }
            | StmtKind::Expr(e) => expr_bound(m, e, memo, visiting),
            StmtKind::JsStore { slice, index, value } => {
                expr_bound(m, slice, memo, visiting).add(expr_bound(m, index, memo, visiting)).add(expr_bound(m, value, memo, visiting))
            }
            StmtKind::Return(Some(e)) => expr_bound(m, e, memo, visiting),
            StmtKind::If { cond, then_, else_ } => expr_bound(m, cond, memo, visiting)
                .add(block_bound(m, then_, memo, visiting).max(block_bound(m, else_, memo, visiting))),
            StmtKind::While { cond, body, step, .. } => {
                let per = expr_bound(m, cond, memo, visiting)
                    .add(block_bound(m, body, memo, visiting))
                    .add(block_bound(m, step, memo, visiting));
                if per == Bound::Finite(0) { per } else { Bound::Unbounded }
            }
            _ => Bound::Finite(0),
        };
        total = total.add(x);
    }
    total
}

fn expr_bound(m: &Module, e: &Expr, memo: &mut Vec<Option<Bound>>, visiting: &mut Vec<bool>) -> Bound {
    match &e.kind {
        ExprKind::Cond(c, a, b) => expr_bound(m, c, memo, visiting)
            .add(expr_bound(m, a, memo, visiting).max(expr_bound(m, b, memo, visiting))),
        _ => {
            let mut b = match &e.kind {
                ExprKind::Intrinsic(k, _) if k.allocates() => Bound::Finite(1),
                ExprKind::Call(f, _) => alloc_bound(m, *f, memo, visiting),
                _ => Bound::Finite(0),
            };
            for c in e.children() {
                b = b.add(expr_bound(m, c, memo, visiting));
            }
            b
        }
    }
}

struct Collector<'a> {
    f: &'a Function,
    sites: Vec<Site>,
    calls: Vec<(FnId, Span)>,
    discharged: Vec<(Span, String)>,
    /// Option-typed locals known to be `Some` here.
    guards: Vec<VarId>,
}

impl Collector<'_> {
    fn block(&mut self, b: &Block) {
        for s in b {
            match &s.kind {
                StmtKind::Let { init: e, .. }
                | StmtKind::Assign { value: e, .. }
                | StmtKind::AssignField { value: e, .. }
                | StmtKind::Expr(e) => self.expr(e),
                // The store itself never traps.
                StmtKind::JsStore { slice, index, value } => {
                    self.expr(slice);
                    self.expr(index);
                    self.expr(value);
                }
                StmtKind::Return(Some(e)) => self.expr(e),
                StmtKind::If { cond, then_, else_ } => {
                    self.expr(cond);
                    self.block(then_);
                    self.block(else_);
                }
                StmtKind::While { cond, body, step, .. } => {
                    self.expr(cond);
                    self.block(body);
                    self.block(step);
                }
                _ => {}
            }
        }
    }

    fn panic(&mut self, span: Span, label: impl Into<String>) {
        self.sites.push(Site { effect: Effect::Panic, span, label: label.into() });
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            // `if is_some(t) { .. unwrap(t) .. }`: the unwrap cannot trap.
            ExprKind::Cond(c, a, b) => {
                self.expr(c);
                let guard = match &c.kind {
                    ExprKind::Intrinsic(Intrinsic::IsSome, args) => match args[0].kind {
                        ExprKind::Var(v) => Some(v),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(v) = guard {
                    self.guards.push(v);
                }
                self.expr(a);
                if guard.is_some() {
                    self.guards.pop();
                }
                self.expr(b);
                return;
            }
            ExprKind::Call(f, _) => self.calls.push((*f, e.span)),
            ExprKind::Intrinsic(Intrinsic::SliceToVec, _) => {
                let label = match self.f.origin {
                    Origin::TypeScript => "`slice` copies the bytes into a new heap buffer",
                    _ => "`to_vec` copies the elements into a new heap buffer",
                };
                self.sites.push(Site { effect: Effect::Alloc, span: e.span, label: label.into() });
            }
            ExprKind::Intrinsic(Intrinsic::Unwrap, args) => {
                let guarded = matches!(args[0].kind, ExprKind::Var(v) if self.guards.contains(&v));
                if guarded {
                    self.discharged.push((e.span, "unwrap guarded by is_some".into()));
                } else {
                    self.panic(e.span, "`unwrap` traps on None");
                }
            }
            ExprKind::Intrinsic(Intrinsic::SubSlice, _) => self.panic(e.span, "`subslice` traps outside the view"),
            ExprKind::Index(..) => self.panic(e.span, "indexing traps out of bounds"),
            ExprKind::Unary(UnOp::Neg, a) if a.ty.is_int() => self.panic(e.span, "integer negation can overflow"),
            ExprKind::Binary(op, a, b) if a.ty.is_int() => match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul => {
                    if !no_overflow(*op, a, b) {
                        self.panic(e.span, format!("`{}` can overflow {}", op.symbol(), a.ty));
                    }
                }
                BinOp::Div | BinOp::Rem => {
                    if !matches!(b.kind, ExprKind::Lit(Lit::Int(v)) if v != 0 && v != -1) {
                        self.panic(e.span, format!("`{}` traps on a zero divisor", op.symbol()));
                    }
                }
                BinOp::Shl | BinOp::Shr => {
                    let bits = a.ty.as_int().unwrap().bits() as i128;
                    if !matches!(b.kind, ExprKind::Lit(Lit::Int(v)) if (0..bits).contains(&v)) {
                        self.panic(e.span, "a shift traps when the amount is too large");
                    }
                }
                _ => {}
            },
            ExprKind::Cast(a) => {
                let fits = match (&a.ty, &e.ty) {
                    (Ty::Int(s), Ty::Int(t)) => {
                        (s.min_value() >= t.min_value() && s.max_value() <= t.max_value())
                            || (matches!(a.kind, ExprKind::Len(_)) && t.bits() == 64)
                    }
                    (Ty::F64, Ty::Int(_)) => false,
                    _ => true,
                };
                if !fits {
                    self.panic(e.span, format!("the cast from {} to {} is checked", a.ty, e.ty));
                }
            }
            _ => {}
        }
        for c in e.children() {
            self.expr(c);
        }
    }
}

/// Literal-only reasoning: both operands are small enough constants or
/// widened bytes. The interval analysis in `zoni-codegen` handles the rest
/// on lowered code; Rattle re-proves it.
fn no_overflow(op: BinOp, a: &Expr, b: &Expr) -> bool {
    fn small(e: &Expr) -> Option<(i128, i128)> {
        match &e.kind {
            ExprKind::Lit(Lit::Int(v)) => Some((*v, *v)),
            ExprKind::Cast(x) => match &x.ty {
                Ty::Int(t) if t.bits() <= 32 => Some((t.min_value(), t.max_value())),
                _ => None,
            },
            _ => None,
        }
    }
    let Some(t) = a.ty.as_int() else { return false };
    let (Some((alo, ahi)), Some((blo, bhi))) = (small(a), small(b)) else { return false };
    let cands = match op {
        BinOp::Add => [alo + blo, ahi + bhi, alo + bhi, ahi + blo],
        BinOp::Sub => [alo - bhi, ahi - blo, alo - blo, ahi - bhi],
        _ => [alo * blo, alo * bhi, ahi * blo, ahi * bhi],
    };
    cands.iter().all(|&v| t.contains(v))
}

/// Check declared budgets. Diagnostics point at the operation that breaks
/// the budget and carry the call path.
pub fn check(m: &Module, effects: &[FnEffects], file: &SourceFile) -> Vec<Diagnostic> {
    let mut out = vec![];
    for (f, fx) in m.functions.iter().zip(effects) {
        let c = &f.contract;
        let path_text = |p: &[Step]| -> Vec<String> {
            p.iter()
                .map(|s| {
                    let (l, col) = file.line_col(s.span.lo);
                    format!("{} at {}:{l}:{col}: {}", s.function, file.name, s.label)
                })
                .collect()
        };
        if let Some(limit) = c.allocations {
            if fx.alloc_bound > Bound::Finite(limit) {
                let path = fx.alloc.clone().unwrap_or_default();
                let site = path.last().map(|s| s.span).unwrap_or(f.span);
                let mut d = Diagnostic::error(
                    "ZV0102",
                    site,
                    if limit == 0 {
                        format!("`{}` requires zero heap allocations, but this operation allocates", f.name)
                    } else {
                        format!("`{}` allows {limit} heap allocation(s) per call, but can make {}", f.name, fx.alloc_bound.describe())
                    },
                )
                .with_label(c.span, "the budget is declared here")
                .with_path(path_text(&path));
                if path.last().is_some_and(|s| s.label.contains("slice")) {
                    d = d
                        .with_note("the copy's size depends on the input")
                        .with_help("alternative available: `subarray(begin, end)` returns a view of the same bytes without copying");
                }
                out.push(d);
            }
        }
        let alloc_reported = out.iter().any(|d: &Diagnostic| d.code == "ZV0102" && d.message.starts_with(&format!("`{}`", f.name)));
        if let Some(allowed) = &c.effects {
            let mutates = fx.mutates.iter().map(|(&i, p)| (Effect::Mutate(i as u32), Some(p)));
            for (eff, path) in [(Effect::Alloc, fx.alloc.as_ref()), (Effect::Panic, fx.panic.as_ref())].into_iter().chain(mutates) {
                if eff == Effect::Alloc && alloc_reported {
                    continue;
                }
                if let Some(p) = path {
                    if !allowed.contains(&eff) {
                        let name = f.effect_name(&eff);
                        let site = p.last().map(|s| s.span).unwrap_or(f.span);
                        out.push(
                            Diagnostic::error("ZV0101", site, format!("`{}` has the effect `{name}`, which its effect set does not allow", f.name))
                                .with_label(c.span, "the effect set is declared here")
                                .with_path(path_text(p)),
                        );
                    }
                }
            }
        }
        if c.panics_never {
            if let Some(p) = &fx.panic {
                let site = p.last().map(|s| s.span).unwrap_or(f.span);
                out.push(
                    Diagnostic::error("ZV0103", site, format!("`{}` promises never to panic, but this operation can trap", f.name))
                        .with_label(c.span, "declared here")
                        .with_path(path_text(p)),
                );
            }
        }
    }
    out
}
