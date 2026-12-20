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
}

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
        Env { reachable: true, ranges, min_len, lt_len }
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
                let lo = if r.lo < old.lo { *THRESHOLDS.iter().rev().find(|&&t| t <= r.lo).unwrap_or(&-MAX_EXACT) } else { r.lo };
                let hi = if r.hi > old.hi { *THRESHOLDS.iter().find(|&&t| t >= r.hi).unwrap_or(&MAX_EXACT) } else { r.hi };
                out.ranges.insert(*k, Range { lo, hi });
            }
        }
        out
    }
    fn kill(&mut self, v: VarId) {
        self.ranges.remove(&v);
        self.min_len.remove(&v);
        self.lt_len.retain(|(i, s)| *i != v && *s != v);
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
/// iterated until the assumed facts equal the observed ones; if that does
/// not happen within a few rounds, nothing is specialized.
pub fn lower_numbers(m: &Module) -> (Module, Report) {
    let m = &clone_internal_entries(m);
    // Start optimistic (every internal f64 parameter is an exact integer)
    // and iterate to a fixpoint where the assumed facts equal the facts
    // observed at every call site. Such a fixpoint is sound by induction on
    // call depth: exported entries assume nothing.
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
    for _ in 0..8 {
        let (out, report, obs, rejected) = lower_with(m, &facts);
        let next = derive_facts(m, &obs, &rejected);
        if std::env::var_os("ZONI_DEBUG_NUMBERS").is_some() {
            eprintln!("numbers: assumed {facts:?}\n         observed {next:?}\n         rejected {rejected:?}");
        }
        if next == facts {
            return (out, report);
        }
        facts = next;
    }
    let (out, report, _, _) = lower_with(m, &HashMap::new());
    (out, report)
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
            StmtKind::Return(Some(e)) => redirect_expr(e, map),
            StmtKind::If { cond, then_, else_ } => {
                redirect_expr(cond, map);
                redirect_block(then_, map);
                redirect_block(else_, map);
            }
            StmtKind::While { cond, body, step, inv } => {
                redirect_expr(cond, map);
                redirect_block(body, map);
                redirect_block(step, map);
                for i in inv {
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
    let c = &f.contract;
    match c.requires.iter().map(|e| rs.clause(e)).collect::<Option<Vec<_>>>() {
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
        crate::restate::Restate { f: self.f, retyped: &self.retyped, ret: if self.ret_ok { self.ret_range } else { None } }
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
                // Unreachable code is kept but not analyzed further.
                out.push(s.clone());
                continue;
            }
            let (mut ss, e2) = self.stmt(s, env);
            out.append(&mut ss);
            env = e2;
        }
        (out, env)
    }

    fn stmt(&mut self, s: &Stmt, env: Env) -> (Block, Env) {
        let span = s.span;
        let mk = |kind| vec![Stmt { kind, span }];
        match &s.kind {
            StmtKind::Let { var, init } | StmtKind::Assign { var, value: init } => {
                let is_let = matches!(s.kind, StmtKind::Let { .. });
                let mut env = env;
                let (value, range) = self.define(*var, init, &env);
                env.kill(*var);
                if let Some(r) = range {
                    env.ranges.insert(*var, r);
                }
                if let Ty::Slice(_) = init.ty {
                    if let Some(n) = self.min_len_of(init, &env) {
                        env.min_len.insert(*var, n);
                    }
                }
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
                (mk(StmtKind::AssignField { var: *var, path: path.clone(), value: v }), env)
            }
            StmtKind::If { cond, then_, else_ } => {
                let c = self.boolean(cond, &env);
                let te = self.refine(&env, cond, true);
                let ee = self.refine(&env, cond, false);
                let (tb, to) = self.block(then_, te);
                let (eb, eo) = self.block(else_, ee);
                (mk(StmtKind::If { cond: c, then_: tb, else_: eb }), to.join(&eo))
            }
            StmtKind::While { cond, body, step, inv } => {
                let was = self.rewriting;
                // Fixpoint without rewriting.
                self.rewriting = false;
                let mut head = env.clone();
                for _ in 0..64 {
                    let next = self.loop_once(cond, body, step, &head).0;
                    let widened = head.widen(&env.join(&next));
                    if widened == head {
                        break;
                    }
                    head = widened;
                }
                self.rewriting = was;
                let (next, exit, (c, b2, s2)) = self.loop_once(cond, body, step, &head);
                let _ = next;
                // Invariants with an exact restatement stay (dropping one only
                // weakens what a later prover is asked to show).
                let inv = {
                    let rs = self.restate();
                    inv.iter().filter_map(|e| rs.clause(e)).collect()
                };
                (mk(StmtKind::While { cond: c, body: b2, step: s2, inv }), exit)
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
            StmtKind::Expr(e) => (mk(StmtKind::Expr(self.any(e, &env))), env),
        }
    }

    /// Analyze one iteration from `head`. Returns the environment flowing
    /// back to the head, the exit environment and the rewritten parts.
    fn loop_once(&mut self, cond: &Expr, body: &Block, step: &Block, head: &Env) -> (Env, Env, (Expr, Block, Block)) {
        let c = self.boolean(cond, head);
        let body_in = self.refine(head, cond, true);
        self.loop_stack.push((Env::dead(), Env::dead()));
        let (b2, body_out) = self.block(body, body_in);
        let (brk, cont) = self.loop_stack.pop().unwrap();
        let step_in = body_out.join(&cont);
        self.loop_stack.push((Env::dead(), Env::dead()));
        let (s2, step_out) = self.block(step, step_in);
        let (brk2, cont2) = self.loop_stack.pop().unwrap();
        let exit = self.refine(head, cond, false).join(&brk).join(&brk2);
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
                if self.round1 {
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
        if by_const || by_fact {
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
