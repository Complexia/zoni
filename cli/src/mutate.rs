//! Deliberately wrong variants (mutants) of a Core function, for
//! `zoni challenge`.
//!
//! Every mutant changes the function body only. Contracts and loop
//! invariants stay exactly as written: the question is whether the
//! *original* specification rejects the wrong code. Mutants are generated
//! in a fixed order from a pre-order numbering of the body's statements and
//! expressions, so the same input always gives the same mutants.

use std::collections::HashMap;

use zoni_core::ir::*;
use zoni_core::print::expr_to_string;
use zoni_core::{Span, Ty};

/// What kind of mistake a mutant plants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    /// One `return` gives a constant (0, 1, -1, None, true, ...) or a parameter.
    ConstantReturn,
    /// Every `return` gives the same constant: always Ok/Err/Some/None/true/false.
    Always,
    /// Literal indices into the same slice are reversed or swapped.
    ByteOrder,
    /// A literal or a comparison operand is off by one, or `<` is `<=`.
    OffByOne,
    /// A parameter use reads a constant or another parameter of the same type.
    IgnoredParameter,
    /// An assignment (a state change) is dropped.
    MissingMutation,
    /// `+`/`-`, `*`/`+`, shifts and bitwise operators are exchanged.
    Arithmetic,
    /// An allocation is inserted, in a function with an allocation budget.
    Allocation,
    /// A loop condition is negated, false or off by one, or the step is dropped.
    LoopTermination,
    /// The operands of a non-commutative operator are swapped.
    SwapOperands,
    /// A branch condition is negated, or `&&`/`||`, `==`/`!=` exchanged.
    Condition,
}

impl Family {
    pub const ALL: [Family; 11] = [
        Family::ConstantReturn,
        Family::Always,
        Family::ByteOrder,
        Family::OffByOne,
        Family::IgnoredParameter,
        Family::MissingMutation,
        Family::Arithmetic,
        Family::Allocation,
        Family::LoopTermination,
        Family::SwapOperands,
        Family::Condition,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Family::ConstantReturn => "constant-return",
            Family::Always => "always",
            Family::ByteOrder => "byte-order",
            Family::OffByOne => "off-by-one",
            Family::IgnoredParameter => "ignored-parameter",
            Family::MissingMutation => "missing-mutation",
            Family::Arithmetic => "arithmetic",
            Family::Allocation => "allocation",
            Family::LoopTermination => "loop-termination",
            Family::SwapOperands => "swap-operands",
            Family::Condition => "condition",
        }
    }
}

/// A replacement for one node of the pre-order numbering.
#[derive(Clone, Debug)]
enum Edit {
    Expr(usize, Expr),
    /// Replace a statement by zero or more statements.
    Stmt(usize, Vec<Stmt>),
}

impl Edit {
    fn at(&self) -> usize {
        match self {
            Edit::Expr(i, _) | Edit::Stmt(i, _) => *i,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Mutant {
    pub family: Family,
    pub description: String,
    /// Where the mutation is (the first edited node).
    pub span: Span,
    edits: Vec<Edit>,
}

impl Mutant {
    /// The function with the mutation applied.
    pub fn apply(&self, f: &Function) -> Function {
        let mut g = f.clone();
        // Edits never nest, so applying them from the last node backwards
        // keeps the numbering of the ones still to apply.
        let mut edits = self.edits.clone();
        edits.sort_by_key(|e| std::cmp::Reverse(e.at()));
        for e in &edits {
            let mut n = 0;
            let done = apply_block(&mut g.body, e, &mut n);
            debug_assert!(done, "edit target exists");
        }
        g
    }
}

// ---- numbering -------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Ctx {
    /// Inside a `while` condition.
    loop_cond: bool,
    /// Inside a `while` step block.
    step: bool,
    /// Innermost enclosing loop, by node index.
    in_loop: Option<usize>,
}

enum Node<'a> {
    Stmt(&'a Stmt),
    Expr(&'a Expr),
}

struct Numbered<'a> {
    nodes: Vec<(Node<'a>, Ctx)>,
    by_ptr: HashMap<*const Expr, usize>,
}

impl<'a> Numbered<'a> {
    fn new(b: &'a Block) -> Numbered<'a> {
        let mut n = Numbered { nodes: vec![], by_ptr: HashMap::new() };
        n.block(b, Ctx::default());
        n
    }
    fn block(&mut self, b: &'a Block, cx: Ctx) {
        for s in b {
            self.stmt(s, cx);
        }
    }
    fn stmt(&mut self, s: &'a Stmt, cx: Ctx) {
        let me = self.nodes.len();
        self.nodes.push((Node::Stmt(s), cx));
        match &s.kind {
            StmtKind::Let { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::AssignField { value: e, .. } | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                self.expr(e, cx)
            }
            StmtKind::JsStore { slice, index, value } => {
                self.expr(slice, cx);
                self.expr(index, cx);
                self.expr(value, cx);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::If { cond, then_, else_ } => {
                self.expr(cond, cx);
                self.block(then_, cx);
                self.block(else_, cx);
            }
            StmtKind::While { cond, body, step, .. } => {
                let inner = Ctx { loop_cond: false, step: false, in_loop: Some(me) };
                self.expr(cond, Ctx { loop_cond: true, ..inner });
                self.block(body, inner);
                self.block(step, Ctx { step: true, ..inner });
            }
        }
    }
    fn expr(&mut self, e: &'a Expr, cx: Ctx) {
        self.by_ptr.insert(e as *const Expr, self.nodes.len());
        self.nodes.push((Node::Expr(e), cx));
        for c in e.children() {
            self.expr(c, cx);
        }
    }
    fn idx(&self, e: &Expr) -> usize {
        self.by_ptr[&(e as *const Expr)]
    }
}

fn children_mut(e: &mut Expr) -> Vec<&mut Expr> {
    match &mut e.kind {
        ExprKind::Lit(_) | ExprKind::Var(_) | ExprKind::None | ExprKind::Result | ExprKind::Old(_) => vec![],
        ExprKind::Unary(_, a) | ExprKind::Len(a) | ExprKind::Cast(a) | ExprKind::Some(a) | ExprKind::Field(a, _) => vec![a],
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) | ExprKind::Get(a, b) | ExprKind::Let(_, a, b) => vec![a, b],
        ExprKind::Cond(a, b, c) => vec![a, b, c],
        ExprKind::Call(_, args) | ExprKind::Intrinsic(_, args) | ExprKind::StructLit(_, args) => args.iter_mut().collect(),
    }
}

fn apply_block(b: &mut Block, e: &Edit, n: &mut usize) -> bool {
    let mut i = 0;
    while i < b.len() {
        if *n == e.at() {
            let Edit::Stmt(_, rep) = e else { panic!("an expression edit names a statement") };
            b.splice(i..i + 1, rep.iter().cloned());
            return true;
        }
        *n += 1;
        let hit = match &mut b[i].kind {
            StmtKind::Let { init: x, .. } | StmtKind::Assign { value: x, .. } | StmtKind::AssignField { value: x, .. } | StmtKind::Expr(x) | StmtKind::Return(Some(x)) => {
                apply_expr(x, e, n)
            }
            StmtKind::JsStore { slice, index, value } => apply_expr(slice, e, n) || apply_expr(index, e, n) || apply_expr(value, e, n),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
            StmtKind::If { cond, then_, else_ } => apply_expr(cond, e, n) || apply_block(then_, e, n) || apply_block(else_, e, n),
            StmtKind::While { cond, body, step, .. } => apply_expr(cond, e, n) || apply_block(body, e, n) || apply_block(step, e, n),
        };
        if hit {
            return true;
        }
        i += 1;
    }
    false
}

fn apply_expr(x: &mut Expr, e: &Edit, n: &mut usize) -> bool {
    if *n == e.at() {
        let Edit::Expr(_, rep) = e else { panic!("a statement edit names an expression") };
        *x = rep.clone();
        return true;
    }
    *n += 1;
    children_mut(x).into_iter().any(|c| apply_expr(c, e, n))
}

// ---- generation --------------------------------------------------------------

fn short(s: String) -> String {
    if s.chars().count() <= 60 {
        return s;
    }
    let head: String = s.chars().take(57).collect();
    format!("{head}...")
}

fn lit_of(v: i128, t: &Ty, span: Span) -> Option<Expr> {
    match t {
        Ty::Int(it) if it.contains(v) => Some(Expr::lit_int(v, *it, span)),
        Ty::F64 => Some(Expr::lit_f64(v as f64, span)),
        _ => None,
    }
}

fn not(e: Expr) -> Expr {
    let span = e.span;
    Expr::new(ExprKind::Unary(UnOp::Not, Box::new(e)), Ty::Bool, span)
}

fn one(t: &Ty, span: Span) -> Option<Expr> {
    lit_of(1, t, span)
}

/// `e ± 1` without a new trap: integers wrap, floats are IEEE.
fn plus_one(e: &Expr, minus: bool) -> Option<Expr> {
    let o = one(&e.ty, e.span)?;
    Some(match &e.ty {
        Ty::Int(_) => Expr::intrinsic(if minus { Intrinsic::WrappingSub } else { Intrinsic::WrappingAdd }, vec![e.clone(), o], e.ty.clone(), e.span),
        _ => Expr::binary(if minus { BinOp::Sub } else { BinOp::Add }, e.clone(), o, e.ty.clone(), e.span),
    })
}

/// Constants of type `t`, for constant returns and ignored parameters.
fn constants(m: &Module, f: &Function, t: &Ty, span: Span) -> Vec<(String, Expr)> {
    let mut out = vec![];
    match t {
        Ty::Bool => {
            out.push(("true".into(), Expr::lit_bool(true, span)));
            out.push(("false".into(), Expr::lit_bool(false, span)));
        }
        Ty::Int(it) => {
            for v in [0, 1, -1] {
                if it.contains(v) {
                    out.push((v.to_string(), Expr::lit_int(v, *it, span)));
                }
            }
        }
        Ty::F64 => {
            for v in [0.0, 1.0, -1.0] {
                out.push((format!("{v}"), Expr::lit_f64(v, span)));
            }
        }
        Ty::Option(inner) => {
            let errors = m.result_errors.iter().find(|(n, _)| n == &f.name).map(|(_, v)| v.clone());
            if let (Some(variants), Ty::Int(it)) = (&errors, &**inner) {
                // `Result<(), E>`: `None` is `Ok(())`, `Some(k)` is variant `k`.
                out.push(("Ok(())".into(), Expr::new(ExprKind::None, t.clone(), span)));
                for (k, v) in variants.iter().enumerate() {
                    let payload = Expr::lit_int(k as i128, *it, span);
                    out.push((format!("Err({v})"), Expr::new(ExprKind::Some(Box::new(payload)), t.clone(), span)));
                }
            } else {
                out.push(("None".into(), Expr::new(ExprKind::None, t.clone(), span)));
                for (label, c) in constants(m, f, inner, span) {
                    out.push((format!("Some({label})"), Expr::new(ExprKind::Some(Box::new(c)), t.clone(), span)));
                }
            }
        }
        _ => {}
    }
    out
}

fn same_expr(m: &Module, f: &Function, a: &Expr, b: &Expr) -> bool {
    a.ty == b.ty && expr_to_string(m, f, a) == expr_to_string(m, f, b)
}

fn integral_lit(e: &Expr) -> Option<i128> {
    match e.kind {
        ExprKind::Lit(Lit::Int(v)) => Some(v),
        ExprKind::Lit(Lit::F64(v)) if v.fract() == 0.0 && v.abs() < 1e15 => Some(v as i128),
        _ => None,
    }
}

/// The place an assignment writes, for descriptions: `from.balance`.
fn place(m: &Module, f: &Function, var: VarId, path: &[u32]) -> String {
    let mut s = f.local(var).name.clone();
    let mut t = f.local(var).ty.clone();
    for &k in path {
        if let Ty::Struct(sid) = t {
            let (name, ft) = &m.structs[sid as usize].fields[k as usize];
            s.push('.');
            s.push_str(name);
            t = ft.clone();
        }
    }
    s
}

fn vars_read(e: &Expr, out: &mut Vec<VarId>) {
    walk_expr(e, &mut |x| {
        if let ExprKind::Var(v) = x.kind {
            out.push(v);
        }
    });
}

/// Every candidate mutant of `f`, in a fixed order: by family, then by
/// position in the body. Candidates may be ill-typed or duplicates; the
/// caller filters them.
/// `source(span)` gives the source text of a span, if it has one, for
/// readable descriptions; Core's printed form is the fallback.
pub fn candidates(m: &Module, f: &Function, source: &dyn Fn(Span) -> Option<String>) -> Vec<Mutant> {
    let nb = Numbered::new(&f.body);
    // Source text where it is the expression's own; a `.zn` `for` loop's
    // desugared parts all point at the whole loop, so they print as Core.
    let pe = |e: &Expr| short(source(e.span).filter(|t| !t.starts_with("for ")).unwrap_or_else(|| expr_to_string(m, f, e)));
    let mut out: Vec<Mutant> = vec![];
    let mut push = |family: Family, description: String, span: Span, edits: Vec<Edit>| out.push(Mutant { family, description, span, edits });
    let param_of = |v: VarId| f.params.iter().position(|&p| p == v);

    // Return sites: the returned expression of each `return e`.
    let returns: Vec<&Expr> = nb
        .nodes
        .iter()
        .filter_map(|(n, _)| match n {
            Node::Stmt(Stmt { kind: StmtKind::Return(Some(e)), .. }) => Some(e),
            _ => None,
        })
        .collect();
    let mut ret_consts = constants(m, f, &f.ret, f.span);
    // The identity of a parameter, where the types allow.
    for (i, &p) in f.params.iter().enumerate() {
        let l = f.local(p);
        if f.mode(i) != ParamMode::Value {
            continue;
        }
        let v = Expr::var(p, l.ty.clone(), f.span);
        if l.ty == f.ret {
            ret_consts.push((format!("parameter `{}`", l.name), v));
        } else if f.ret == Ty::Option(Box::new(l.ty.clone())) {
            ret_consts.push((format!("Some(parameter `{}`)", l.name), Expr::new(ExprKind::Some(Box::new(v)), f.ret.clone(), f.span)));
        }
    }

    // constant-return
    for e in &returns {
        for (label, c) in &ret_consts {
            if same_expr(m, f, e, c) {
                continue;
            }
            let c = Expr { span: e.span, ..c.clone() };
            let shown = pe(e);
            let shown = if shown.starts_with("return") { shown } else { format!("return {shown}") };
            push(Family::ConstantReturn, format!("`{shown}` returns {label}"), e.span, vec![Edit::Expr(nb.idx(e), c)]);
        }
    }
    // always
    if !returns.is_empty() {
        for (label, c) in &ret_consts {
            let edits: Vec<Edit> = returns.iter().map(|e| Edit::Expr(nb.idx(e), Expr { span: e.span, ..c.clone() })).collect();
            push(Family::Always, format!("every `return` returns {label}"), returns[0].span, edits);
        }
    }

    // byte-order: literal indices into the same slice.
    let mut groups: Vec<(String, Vec<(&Expr, i128)>)> = vec![];
    for (n, _) in &nb.nodes {
        let Node::Expr(e) = n else { continue };
        let (s, i) = match &e.kind {
            ExprKind::Index(s, i) | ExprKind::Get(s, i) => (&**s, &**i),
            ExprKind::Intrinsic(Intrinsic::JsIndex, a) if a.len() == 2 => (&a[0], &a[1]),
            _ => continue,
        };
        let Some(v) = integral_lit(i) else { continue };
        let key = expr_to_string(m, f, s);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, g)) => g.push((i, v)),
            None => groups.push((key, vec![(i, v)])),
        }
    }
    for (slice, g) in &groups {
        let mut vals: Vec<i128> = g.iter().map(|(_, v)| *v).collect();
        vals.sort();
        vals.dedup();
        if vals.len() < 2 {
            continue;
        }
        let relit = |i: &Expr, v: i128| lit_of(v, &i.ty, i.span);
        let (lo, hi) = (vals[0], vals[vals.len() - 1]);
        let edits: Vec<Edit> = g.iter().filter(|(_, v)| lo + hi - v != *v).filter_map(|(i, v)| Some(Edit::Expr(nb.idx(i), relit(i, lo + hi - v)?))).collect();
        push(Family::ByteOrder, format!("reverse the order of the indices {lo}..={hi} into `{slice}`"), g[0].0.span, edits);
        for w in vals.windows(2) {
            let (a, b) = (w[0], w[1]);
            let edits: Vec<Edit> = g
                .iter()
                .filter(|(_, v)| *v == a || *v == b)
                .filter_map(|(i, v)| Some(Edit::Expr(nb.idx(i), relit(i, if *v == a { b } else { a })?)))
                .collect();
            push(Family::ByteOrder, format!("swap the indices {a} and {b} into `{slice}`"), g[0].0.span, edits);
        }
    }

    // Expression-level families.
    for (k, (n, cx)) in nb.nodes.iter().enumerate() {
        let Node::Expr(e) = n else { continue };
        let span = e.span;
        let fam_cmp = if cx.loop_cond { Family::LoopTermination } else { Family::OffByOne };
        let fam_arith = if cx.step { Family::LoopTermination } else { Family::Arithmetic };
        match &e.kind {
            // off-by-one on literals
            ExprKind::Lit(Lit::Int(v)) => {
                for d in [1, -1] {
                    if let Some(c) = lit_of(v + d, &e.ty, span) {
                        push(if cx.loop_cond || cx.step { Family::LoopTermination } else { Family::OffByOne }, format!("`{}` becomes `{}`", pe(e), short(expr_to_string(m, f, &c))), span, vec![Edit::Expr(k, c)]);
                    }
                }
            }
            ExprKind::Lit(Lit::F64(v)) if v.is_finite() => {
                for d in [1.0, -1.0] {
                    let c = Expr::lit_f64(v + d, span);
                    push(if cx.loop_cond || cx.step { Family::LoopTermination } else { Family::OffByOne }, format!("`{}` becomes `{}`", pe(e), short(expr_to_string(m, f, &c))), span, vec![Edit::Expr(k, c)]);
                }
            }
            ExprKind::Binary(op, a, b) => {
                let with = |op2: BinOp, a: &Expr, b: &Expr| Expr::binary(op2, a.clone(), b.clone(), e.ty.clone(), span);
                let mut swaps: Vec<(Family, BinOp)> = vec![];
                match op {
                    BinOp::Lt => swaps.push((fam_cmp, BinOp::Le)),
                    BinOp::Le => swaps.push((fam_cmp, BinOp::Lt)),
                    BinOp::Gt => swaps.push((fam_cmp, BinOp::Ge)),
                    BinOp::Ge => swaps.push((fam_cmp, BinOp::Gt)),
                    BinOp::Eq => swaps.push((Family::Condition, BinOp::Ne)),
                    BinOp::Ne => swaps.push((Family::Condition, BinOp::Eq)),
                    BinOp::And => swaps.push((Family::Condition, BinOp::Or)),
                    BinOp::Or => swaps.push((Family::Condition, BinOp::And)),
                    BinOp::Add => swaps.extend([(fam_arith, BinOp::Sub), (fam_arith, BinOp::Mul)]),
                    BinOp::Sub => swaps.push((fam_arith, BinOp::Add)),
                    BinOp::Mul => swaps.push((fam_arith, BinOp::Add)),
                    BinOp::Shl => swaps.push((fam_arith, BinOp::Shr)),
                    BinOp::Shr => swaps.push((fam_arith, BinOp::Shl)),
                    BinOp::BitAnd => swaps.push((fam_arith, BinOp::BitOr)),
                    BinOp::BitOr => swaps.push((fam_arith, BinOp::BitAnd)),
                    BinOp::BitXor => swaps.push((fam_arith, BinOp::BitOr)),
                    _ => {}
                }
                for (fam, op2) in swaps {
                    push(fam, format!("`{}` uses `{}` instead of `{}`", pe(e), op2.symbol(), op.symbol()), span, vec![Edit::Expr(k, with(op2, a, b))]);
                }
                // Comparison operands off by one (literal operands are
                // covered by the literal mutants).
                if op.is_comparison() && a.ty.is_numeric() {
                    for (side, x) in [("left", &**a), ("right", &**b)] {
                        if integral_lit(x).is_some() {
                            continue;
                        }
                        for minus in [false, true] {
                            let Some(x2) = plus_one(x, minus) else { continue };
                            let (a2, b2) = if side == "left" { (&x2, &**b) } else { (&**a, &x2) };
                            push(fam_cmp, format!("`{}` compares `{}` {} 1", pe(e), pe(x), if minus { "-" } else { "+" }), span, vec![Edit::Expr(k, with(*op, a2, b2))]);
                        }
                    }
                }
                if matches!(op, BinOp::Sub | BinOp::Div | BinOp::Rem | BinOp::Shl | BinOp::Shr | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) && !same_expr(m, f, a, b) {
                    push(Family::SwapOperands, format!("`{}` with its operands swapped", pe(e)), span, vec![Edit::Expr(k, with(*op, b, a))]);
                }
            }
            ExprKind::Intrinsic(i, args) => {
                let other = match i {
                    Intrinsic::WrappingAdd => Some(Intrinsic::WrappingSub),
                    Intrinsic::WrappingSub => Some(Intrinsic::WrappingAdd),
                    Intrinsic::WrappingShl => Some(Intrinsic::WrappingShr),
                    Intrinsic::WrappingShr => Some(Intrinsic::WrappingShl),
                    Intrinsic::SaturatingAdd => Some(Intrinsic::SaturatingSub),
                    Intrinsic::SaturatingSub => Some(Intrinsic::SaturatingAdd),
                    Intrinsic::F64Min => Some(Intrinsic::F64Max),
                    Intrinsic::F64Max => Some(Intrinsic::F64Min),
                    Intrinsic::F64Floor => Some(Intrinsic::F64Trunc),
                    _ => None,
                };
                if let Some(o) = other {
                    push(fam_arith, format!("`{}` uses `{}` instead of `{}`", pe(e), o.name(), i.name()), span, vec![Edit::Expr(k, Expr::intrinsic(o, args.clone(), e.ty.clone(), span))]);
                }
            }
            ExprKind::Cond(c, a, b) => {
                let flipped = Expr::new(ExprKind::Cond(Box::new(not((**c).clone())), a.clone(), b.clone()), e.ty.clone(), span);
                push(Family::Condition, format!("`{}` with its condition negated", pe(e)), span, vec![Edit::Expr(k, flipped)]);
            }
            _ => {}
        }
    }

    // ignored-parameter: every use, then each use on its own.
    for &p in &f.params {
        let l = f.local(p);
        let uses: Vec<usize> = nb
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(k, (n, _))| match n {
                Node::Expr(Expr { kind: ExprKind::Var(v), .. }) if *v == p => Some(k),
                _ => None,
            })
            .collect();
        if uses.is_empty() {
            continue;
        }
        let mut reps: Vec<(String, Expr)> = constants(m, f, &l.ty, f.span).into_iter().filter(|(_, c)| !matches!(c.ty, Ty::Option(_)) || matches!(c.kind, ExprKind::None)).take(2).collect();
        for &q in &f.params {
            if q != p && f.local(q).ty == l.ty {
                reps.push((format!("`{}`", f.local(q).name), Expr::var(q, l.ty.clone(), f.span)));
            }
        }
        for (label, c) in &reps {
            let at = |k: usize| match &nb.nodes[k].0 {
                Node::Expr(e) => e.span,
                Node::Stmt(s) => s.span,
            };
            if uses.len() > 1 {
                let edits = uses.iter().map(|&k| Edit::Expr(k, Expr { span: at(k), ..c.clone() })).collect();
                push(Family::IgnoredParameter, format!("parameter `{}` is ignored: every use reads {label}", l.name), at(uses[0]), edits);
            }
            for &k in &uses {
                push(Family::IgnoredParameter, format!("this use of `{}` reads {label}", l.name), at(k), vec![Edit::Expr(k, Expr { span: at(k), ..c.clone() })]);
            }
        }
    }

    // Statement-level families.
    let alloc_budget = f.contract.allocations.is_some() || f.contract.effects.as_ref().is_some_and(|e| !e.contains(&Effect::Alloc));
    let slice_param = f.params.iter().copied().find(|&p| matches!(f.local(p).ty, Ty::Slice(_)));
    let alloc_stmt = |span: Span| -> Option<Stmt> {
        let p = slice_param?;
        let t = f.local(p).ty.clone();
        let Ty::Slice(el) = &t else { return None };
        let e = Expr::intrinsic(Intrinsic::SliceToVec, vec![Expr::var(p, t.clone(), span)], Ty::Vec(el.clone()), span);
        Some(Stmt { kind: StmtKind::Expr(e), span })
    };
    if alloc_budget {
        if let (Some(first), Some(s)) = (f.body.first(), f.body.first().and_then(|s| alloc_stmt(s.span))) {
            let name = &f.local(slice_param.unwrap()).name;
            push(Family::Allocation, format!("copies `{name}` with `to_vec` on entry"), first.span, vec![Edit::Stmt(0, vec![s, first.clone()])]);
        }
    }
    for (k, (n, cx)) in nb.nodes.iter().enumerate() {
        let Node::Stmt(s) = n else { continue };
        match &s.kind {
            StmtKind::Assign { var, value } | StmtKind::AssignField { var, value, .. } => {
                let path: &[u32] = match &s.kind {
                    StmtKind::AssignField { path, .. } => path,
                    _ => &[],
                };
                let what = place(m, f, *var, path);
                // `x += 1` in the source is `x = x + 1` in Core.
                let shown = match source(s.span) {
                    Some(t) if !t.contains('\n') && t.chars().count() <= 60 => t,
                    _ => format!("{what} = {}", short(expr_to_string(m, f, value))),
                };
                let inout = param_of(*var).is_some_and(|i| f.mode(i) == ParamMode::InOut);
                let mut loop_vars = vec![];
                if let Some(Node::Stmt(Stmt { kind: StmtKind::While { cond, .. }, .. })) = cx.in_loop.map(|i| &nb.nodes[i].0) {
                    vars_read(cond, &mut loop_vars);
                }
                let (fam, desc) = if cx.step {
                    (Family::LoopTermination, format!("drops the loop step `{shown}`"))
                } else if loop_vars.contains(var) {
                    (Family::LoopTermination, format!("drops the loop update `{shown}`"))
                } else if inout {
                    (Family::MissingMutation, format!("drops the write to in-out parameter `{what}`: `{shown}`"))
                } else {
                    (Family::MissingMutation, format!("drops the assignment `{shown}`"))
                };
                push(fam, desc, s.span, vec![Edit::Stmt(k, vec![])]);
            }
            StmtKind::JsStore { slice, index, value } => {
                let shown = match source(s.span) {
                    Some(t) if !t.contains('\n') && t.chars().count() <= 60 => t,
                    _ => format!("{}[{}] = {}", pe(slice), pe(index), pe(value)),
                };
                push(Family::MissingMutation, format!("drops the write `{shown}`"), s.span, vec![Edit::Stmt(k, vec![])]);
            }
            StmtKind::If { cond, then_, else_ } => {
                let neg = Stmt { kind: StmtKind::If { cond: not(cond.clone()), then_: then_.clone(), else_: else_.clone() }, span: s.span };
                push(Family::Condition, format!("`if {}` with its condition negated", pe(cond)), s.span, vec![Edit::Stmt(k, vec![neg])]);
            }
            StmtKind::While { cond, body, step, inv, dec } => {
                let w = |cond: Expr, body: Block, step: Block| Stmt { kind: StmtKind::While { cond, body, step, inv: inv.clone(), dec: dec.clone() }, span: s.span };
                // `while c`, or a `.zn` `for` loop's header.
                let head = match source(s.span) {
                    Some(t) if t.starts_with("for ") => t.split(" invariant ").next().unwrap_or(&t).split(" {").next().unwrap_or(&t).to_string(),
                    _ => format!("while {}", pe(cond)),
                };
                push(Family::LoopTermination, format!("`{head}` with its condition negated"), s.span, vec![Edit::Stmt(k, vec![w(not(cond.clone()), body.clone(), step.clone())])]);
                push(Family::LoopTermination, format!("`{head}` never runs its body"), s.span, vec![Edit::Stmt(k, vec![w(Expr::lit_bool(false, cond.span), body.clone(), step.clone())])]);
                if !step.is_empty() {
                    push(Family::LoopTermination, format!("`{head}` loses its step"), s.span, vec![Edit::Stmt(k, vec![w(cond.clone(), body.clone(), vec![])])]);
                }
                if alloc_budget {
                    if let Some(a) = alloc_stmt(s.span) {
                        let name = &f.local(slice_param.unwrap()).name;
                        let mut b2 = vec![a];
                        b2.extend(body.iter().cloned());
                        push(Family::Allocation, format!("copies `{name}` with `to_vec` on every iteration of `{head}`"), s.span, vec![Edit::Stmt(k, vec![w(cond.clone(), b2, step.clone())])]);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Pick at most `max` of `ms`, round-robin over the families in
/// `Family::ALL` order, so every family is represented. Returns indices into
/// `ms`, in their original order. Deterministic.
pub fn select(ms: &[Mutant], max: usize) -> Vec<usize> {
    if ms.len() <= max {
        return (0..ms.len()).collect();
    }
    let mut by: Vec<std::collections::VecDeque<usize>> = Family::ALL.iter().map(|_| Default::default()).collect();
    for (k, mu) in ms.iter().enumerate() {
        let i = Family::ALL.iter().position(|&f| f == mu.family).unwrap();
        by[i].push_back(k);
    }
    let mut out = vec![];
    while out.len() < max && by.iter().any(|q| !q.is_empty()) {
        for q in by.iter_mut() {
            if out.len() < max {
                if let Some(k) = q.pop_front() {
                    out.push(k);
                }
            }
        }
    }
    out.sort();
    out
}
