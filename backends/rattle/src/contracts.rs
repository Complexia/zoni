//! Core contracts as Rattle `ensures` clauses (AnTT propositions).
//!
//! A Core contract is about mathematical integers, so every integer becomes
//! an `ℤ` (`pos n` for an unsigned value) and subtraction stays exact. The
//! generated function returns `Result<T, Trap>`, and a Core `ensures` speaks
//! about a normal return, so each clause holds in the `Ok` branch, assuming
//! the `requires`. A clause that uses something without a translation
//! (calls, division, floats, slices' contents) is left out, and so is the
//! contract of a function whose `requires` cannot all be translated.
//!
//! `is_some(e)` and `unwrap(e)` split on `e` first. A clause holds only
//! where Core can evaluate it: `unwrap` of `None` and a conversion that does
//! not fit trap, so they make the clause false unless `and`, `or` or a
//! conditional skips them, as in Core.

use std::collections::BTreeMap;
use zoni_core::ir::{BinOp, Expr, ExprKind, Function, Intrinsic, Lit, Module, ParamMode, UnOp};
use zoni_core::Ty;

/// The clauses for `f`.
#[derive(Default)]
pub struct Translated {
    pub clauses: Vec<String>,
    /// Of the clauses, how many state a Core `ensures` (the rest restate a
    /// one-line body).
    pub from_core: usize,
    /// Core `ensures` clauses with no translation.
    pub untranslated: usize,
    /// Core `ensures` clauses that number lowering could not restate.
    pub unrestated: usize,
    /// Why there are no clauses at all, if that is not just a missing contract.
    pub why_none: Option<String>,
}

pub fn ensures(m: &Module, f: &Function) -> Translated {
    let c = &f.contract;
    let mut reqs = vec![];
    for r in &c.requires {
        let mut t = Tr::new(m, f);
        t.entry = true;
        match t.clause(r) {
            Some(p) => reqs.push(p),
            None => {
                return Translated { untranslated: c.ensures.len(), unrestated: c.unrestated, why_none: Some("a `requires` has no Rattle translation".into()), ..Default::default() };
            }
        }
    }
    let mut out = vec![];
    let mut skipped = 0;
    // Rattle proves each function on its own, so a helper whose body is a
    // single `return e` also says `result == e` (Z3 inlines it instead).
    let defining = match f.body.as_slice() {
        [zoni_core::ir::Stmt { kind: zoni_core::ir::StmtKind::Return(Some(e)), .. }] if e.ty == f.ret && matches!(f.ret, Ty::Bool | Ty::Int(_)) => {
            Some(Expr::new(ExprKind::Binary(BinOp::Eq, Box::new(Expr::new(ExprKind::Result, f.ret.clone(), e.span)), Box::new(e.clone())), Ty::Bool, e.span))
        }
        _ => None,
    };
    let mut from_core = 0;
    for (k, e) in c.ensures.iter().chain(defining.as_ref()).enumerate() {
        match Tr::new(m, f).clause(e) {
            Some(p) => {
                let body = if reqs.is_empty() { p } else { format!("({}) → ({p})", reqs.join(" × ")) };
                out.push(format!("elim result [ Ok zr ↦ {body} | Err zt ↦ ⊤ ]"));
                from_core += usize::from(k < c.ensures.len());
            }
            None => skipped += usize::from(k < c.ensures.len()),
        }
    }
    // Clauses that number lowering could not restate exactly over its
    // integer types count as untranslated too.
    let why_none = match (out.is_empty(), c.ensures.is_empty(), c.unrestated) {
        _ if c.requires_unrestated && c.unrestated > 0 => Some(format!(
            "a `requires` has no exact integer restatement after number lowering, so its {} `ensures` clause(s) are left out",
            c.unrestated
        )),
        (true, false, _) => Some("no `ensures` clause has a Rattle translation".to_string()),
        (true, true, n) if n > 0 => Some(format!("number lowering found no exact integer restatement of its {n} `ensures` clause(s)")),
        _ => None,
    };
    Translated { clauses: out, from_core, untranslated: skipped, unrestated: c.unrestated, why_none }
}

/// A loop's invariant as a proposition about its state `now`, for
/// `proofs/Invariants.antt`: the Core invariants that have a translation,
/// assuming the function's `requires` (Rattle proves each loop with only
/// what the function knows). Leaving a clause out only weakens what Rattle
/// is asked to prove, since it checks the invariant on entry and after each
/// iteration. `None` when no clause has a translation.
pub fn invariant(m: &Module, f: &Function, inv: &[Expr]) -> Option<String> {
    let mut reqs = vec![];
    for r in &f.contract.requires {
        let mut t = Tr::new(m, f);
        t.now = true;
        t.entry = true;
        reqs.push(t.clause(r)?);
    }
    let clauses: Vec<String> = inv
        .iter()
        .filter_map(|e| {
            let mut t = Tr::new(m, f);
            t.now = true;
            t.clause(e)
        })
        .collect();
    if clauses.is_empty() {
        return None;
    }
    let p = clauses.iter().map(|c| format!("({c})")).collect::<Vec<_>>().join(" × ");
    Some(if reqs.is_empty() { p } else { format!("({}) → ({p})", reqs.join(" × ")) })
}

struct Tr<'m> {
    m: &'m Module,
    f: &'m Function,
    /// Option-valued terms already split on: their text, whether this branch
    /// is `Some`, and the payload's name.
    split: BTreeMap<String, (bool, String)>,
    n: u32,
    /// In a `requires`: an in-out parameter is its value on entry.
    entry: bool,
    /// In a loop invariant: variables are fields of the loop state `now`,
    /// and (with `entry`) parameters are its arguments on entry, `now.args`.
    now: bool,
}

impl<'m> Tr<'m> {
    fn new(m: &'m Module, f: &'m Function) -> Self {
        Tr { m, f, split: BTreeMap::new(), n: 0, entry: false, now: false }
    }

    /// A whole clause: split on each option that it inspects, then
    /// translate. The clause holds only if it is also defined.
    fn clause(&mut self, e: &Expr) -> Option<String> {
        let mut opts = vec![];
        inspected(e, &mut opts);
        self.with_splits(e, &opts)
    }

    fn with_splits(&mut self, e: &Expr, opts: &[&Expr]) -> Option<String> {
        let Some((first, rest)) = opts.split_first() else {
            let (p, d) = self.prop(e)?;
            return Some(and(&d, &p));
        };
        let (key, _) = self.term(first)?;
        if self.split.contains_key(&key) {
            return self.with_splits(e, rest);
        }
        self.n += 1;
        let u = format!("zu{}", self.n);
        self.split.insert(key.clone(), (true, u.clone()));
        let some = self.with_splits(e, rest)?;
        self.split.insert(key.clone(), (false, u.clone()));
        let none = self.with_splits(e, rest)?;
        self.split.remove(&key);
        Some(format!("elim {key} [ Some {u} ↦ {some} | None ↦ {none} ]"))
    }

    fn param(&self, v: u32) -> Option<(usize, String)> {
        let i = self.f.params.iter().position(|&p| p == v)?;
        let name = format!("v{v}_{}", ident(&self.f.locals[v as usize].name));
        Some((i, name))
    }

    /// A variable as the loop state sees it.
    fn state_var(&self, v: u32, old: bool) -> Option<String> {
        let l = self.f.locals.get(v as usize)?;
        let name = format!("v{v}_{}", ident(&l.name));
        let param = self.f.params.iter().position(|&p| p == v);
        let base = match param {
            Some(_) if old => format!("now.args.{name}"),
            None if old => return None,
            _ => format!("now.{name}"),
        };
        Some(match (param.map(|i| self.f.mode(i)), &l.ty) {
            (Some(ParamMode::InOut), _) => format!("{base}.old"),
            (_, Ty::Slice(_)) => format!("{base}.now"),
            _ => base,
        })
    }

    // Each translation below returns a term and the condition under which
    // Core can evaluate it (`⊤` when it always can). Core evaluates both
    // operands of an arithmetic or comparison operator, left to right, and
    // the right side of `and`, `or` and a conditional only when needed.

    /// A value: struct, slice, option or the payload of a split.
    fn term(&mut self, e: &Expr) -> Option<(String, String)> {
        match &e.kind {
            ExprKind::Result => Some(("zr".into(), TOP.into())),
            ExprKind::Var(v) | ExprKind::Old(v) if self.now => {
                let old = self.entry || matches!(e.kind, ExprKind::Old(_));
                Some((self.state_var(*v, old)?, TOP.into()))
            }
            ExprKind::Var(v) | ExprKind::Old(v) => {
                let (i, name) = self.param(*v)?;
                let old = self.entry || matches!(e.kind, ExprKind::Old(_));
                let t = match (self.f.mode(i), &self.f.locals[*v as usize].ty) {
                    (ParamMode::InOut, _) => format!("{name}.{}", if old { "old" } else { "new" }),
                    (_, Ty::Slice(_)) => format!("{name}.now"),
                    _ => name,
                };
                Some((t, TOP.into()))
            }
            ExprKind::Field(s, i) => {
                let Ty::Struct(sid) = &s.ty else { return None };
                let (base, d) = self.term(s)?;
                Some((format!("{base}.f_{}", ident(&self.m.structs[*sid as usize].fields[*i as usize].0)), d))
            }
            ExprKind::Intrinsic(Intrinsic::Unwrap, a) => {
                let (key, d) = self.term(&a[0])?;
                let (some, u) = self.split.get(&key)?.clone();
                if some {
                    return Some((u, d));
                }
                // `unwrap` of `None` traps: the clause is not defined there.
                // The stand-in only has to have the payload's type.
                let dummy = match &e.ty {
                    Ty::Bool => "false",
                    Ty::Int(t) if t.signed() => "pos 0",
                    Ty::Int(_) => "0",
                    _ => return None,
                };
                Some((dummy.into(), BOT.into()))
            }
            _ => None,
        }
    }

    /// An integer as an `ℤ`.
    fn int(&mut self, e: &Expr) -> Option<(String, String)> {
        let Ty::Int(t) = &e.ty else { return None };
        match &e.kind {
            ExprKind::Lit(Lit::Int(v)) => Some((zlit(*v), TOP.into())),
            ExprKind::Binary(op, a, b) => {
                let o = match op {
                    BinOp::Add => "+ℤ",
                    BinOp::Sub => "-ℤ",
                    BinOp::Mul => "*ℤ",
                    _ => return None,
                };
                let ((x, dx), (y, dy)) = (self.int(a)?, self.int(b)?);
                Some((format!("({x} {o} {y})"), and(&dx, &dy)))
            }
            ExprKind::Unary(UnOp::Neg, a) => {
                let (x, d) = self.int(a)?;
                Some((format!("(pos 0 -ℤ {x})"), d))
            }
            // A conversion keeps the value, and traps unless it fits.
            ExprKind::Cast(a) if matches!(a.ty, Ty::Int(_)) => {
                let (x, d) = self.int(a)?;
                let fits = format!("({} ≤ℤ {x}) × ({x} ≤ℤ {})", zlit(t.min_value()), zlit(t.max_value()));
                Some((x, and(&d, &fits)))
            }
            ExprKind::Len(s) => {
                let (x, d) = self.term(s)?;
                Some((format!("pos (length {x})"), d))
            }
            _ => {
                let (x, d) = self.term(e)?;
                Some((if t.signed() { x } else { format!("pos ({x})") }, d))
            }
        }
    }

    fn prop(&mut self, e: &Expr) -> Option<(String, String)> {
        match &e.kind {
            ExprKind::Lit(Lit::Bool(b)) => Some((if *b { TOP } else { BOT }.into(), TOP.into())),
            ExprKind::Unary(UnOp::Not, a) => {
                let (p, d) = self.prop(a)?;
                Some((format!("¬ ({p})"), d))
            }
            ExprKind::Binary(op, a, b) => {
                let (a, b) = (a.as_ref(), b.as_ref());
                match op {
                    BinOp::And => {
                        let ((p, dp), (q, dq)) = (self.prop(a)?, self.prop(b)?);
                        Some((format!("({p}) × ({q})"), and(&dp, &implies(&p, &dq))))
                    }
                    BinOp::Or => {
                        let ((p, dp), (q, dq)) = (self.prop(a)?, self.prop(b)?);
                        Some((format!("({p}) ⊎ ({q})"), and(&dp, &implies(&format!("¬ ({p})"), &dq))))
                    }
                    BinOp::Eq | BinOp::Ne if a.ty == Ty::Bool => {
                        let ((x, dx), (y, dy)) = (self.prop(a)?, self.prop(b)?);
                        let iff = format!("(({x}) → ({y})) × (({y}) → ({x}))");
                        Some((if *op == BinOp::Eq { iff } else { format!("¬ ({iff})") }, and(&dx, &dy)))
                    }
                    _ if matches!(a.ty, Ty::Int(_)) => {
                        let ((x, dx), (y, dy)) = (self.int(a)?, self.int(b)?);
                        let p = match op {
                            BinOp::Eq => format!("{x} ≡ {y}"),
                            BinOp::Ne => format!("¬ ({x} ≡ {y})"),
                            BinOp::Lt => format!("{x} <ℤ {y}"),
                            BinOp::Le => format!("{x} ≤ℤ {y}"),
                            BinOp::Gt => format!("{y} <ℤ {x}"),
                            BinOp::Ge => format!("{y} ≤ℤ {x}"),
                            _ => return None,
                        };
                        Some((p, and(&dx, &dy)))
                    }
                    _ => None,
                }
            }
            ExprKind::Cond(c, a, b) => {
                let ((c, dc), (a, da), (b, db)) = (self.prop(c)?, self.prop(a)?, self.prop(b)?);
                let p = format!("(({c}) → ({a})) × (¬ ({c}) → ({b}))");
                let d = and(&dc, &and(&implies(&c, &da), &implies(&format!("¬ ({c})"), &db)));
                Some((p, d))
            }
            ExprKind::Intrinsic(Intrinsic::IsSome, a) => {
                let (key, d) = self.term(&a[0])?;
                let (some, _) = self.split.get(&key)?;
                Some((if *some { TOP } else { BOT }.into(), d))
            }
            _ if e.ty == Ty::Bool => {
                let (t, d) = self.term(e)?;
                Some((format!("{t} ≡ true"), d))
            }
            _ => None,
        }
    }
}

const TOP: &str = "⊤";
const BOT: &str = "⊥";

fn and(a: &str, b: &str) -> String {
    match (a, b) {
        (TOP, x) | (x, TOP) => x.to_string(),
        (BOT, _) | (_, BOT) => BOT.to_string(),
        _ => format!("({a}) × ({b})"),
    }
}

fn implies(a: &str, b: &str) -> String {
    if b == TOP { TOP.into() } else { format!("({a}) → ({b})") }
}

fn zlit(v: i128) -> String {
    if v >= 0 { format!("pos {v}") } else { format!("(pos 0 -ℤ pos {})", -v) }
}

/// The option-valued expressions that `is_some` or `unwrap` inspect
/// (duplicates are skipped when splitting, by their translation).
fn inspected<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
    zoni_core::ir::walk_expr(e, &mut |x| {
        if let ExprKind::Intrinsic(Intrinsic::IsSome | Intrinsic::Unwrap, a) = &x.kind {
            out.push(&a[0]);
        }
    });
}

use crate::ident;
