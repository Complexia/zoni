//! Well-formedness checker for Core. Frontends produce typed Core directly;
//! this pass re-validates it independently so that a frontend bug surfaces as
//! a diagnostic instead of a miscompilation.

use crate::diag::Diagnostic;
use crate::ir::*;
use crate::span::Span;
use crate::ty::{IntTy, Ty};

pub fn check_module(m: &Module) -> Vec<Diagnostic> {
    let mut diags = vec![];
    for (i, f) in m.functions.iter().enumerate() {
        let mut c = Checker { m, f, fn_id: i as FnId, diags: &mut diags, loop_depth: 0, bound: vec![false; f.locals.len()] };
        c.function();
    }
    // A clause is not executed: calling a function that writes memory from
    // one would give the clause an effect.
    // (Not with other errors: a call may then name no function.)
    let stores = if diags.is_empty() { crate::ir::stores(m) } else { vec![] };
    if stores.contains(&true) {
        for f in &m.functions {
            for (span, g) in storing_clause_calls(m, f, &stores) {
                diags.push(Diagnostic::error("ZC0001", span, format!("invalid Core in `{}`: a contract clause calls `{}`, which writes to a byte array", f.name, m.functions[g as usize].name)));
            }
        }
    }
    // Termination measures are integers, and the functions of one recursive
    // cycle compare theirs lexicographically, so they must have one length.
    let (comp, _) = crate::ir::call_sccs(m);
    let mut len_of: std::collections::HashMap<usize, (usize, &str)> = Default::default();
    for (i, f) in m.functions.iter().enumerate() {
        let mut measures: Vec<&Expr> = f.contract.decreases.iter().collect();
        crate::ir::walk_block_stmts(&f.body, &mut |s| {
            if let StmtKind::While { dec, .. } = &s.kind {
                measures.extend(dec.iter());
            }
        });
        for d in measures {
            if !d.ty.is_int() && d.ty != Ty::F64 {
                diags.push(Diagnostic::error("ZC0001", d.span, format!("invalid Core in `{}`: a `decreases` measure must be an integer or an f64, not {}", f.name, d.ty)));
            }
        }
        if f.contract.decreases.is_empty() {
            continue;
        }
        match len_of.get(&comp[i]) {
            Some(&(n, g)) if n != f.contract.decreases.len() => diags.push(Diagnostic::error(
                "ZC0001",
                f.span,
                format!("invalid Core in `{}`: its `decreases` has {} clause(s) but `{g}`, in the same recursive cycle, has {n}", f.name, f.contract.decreases.len()),
            )),
            Some(_) => {}
            None => {
                len_of.insert(comp[i], (f.contract.decreases.len(), f.name.as_str()));
            }
        }
    }
    diags
}

/// Calls in `f`'s contract clauses, invariants and measures to functions
/// that write memory (`stores`).
pub fn storing_clause_calls(m: &Module, f: &Function, stores: &[bool]) -> Vec<(Span, FnId)> {
    let c = &f.contract;
    let mut clauses: Vec<&Expr> = c.requires.iter().chain(&c.ensures).chain(&c.decreases).collect();
    walk_block_stmts(&f.body, &mut |s| {
        if let StmtKind::While { inv, dec, .. } = &s.kind {
            clauses.extend(inv.iter().chain(dec));
        }
    });
    let mut out = vec![];
    for e in clauses {
        walk_expr(e, &mut |x| {
            if let ExprKind::Call(g, _) = x.kind {
                if (g as usize) < m.functions.len() && stores[g as usize] {
                    out.push((x.span, g));
                }
            }
        });
    }
    out
}

struct Checker<'a> {
    m: &'a Module,
    f: &'a Function,
    #[allow(dead_code)]
    fn_id: FnId,
    diags: &'a mut Vec<Diagnostic>,
    loop_depth: u32,
    bound: Vec<bool>,
}

impl Checker<'_> {
    fn err(&mut self, span: Span, msg: impl Into<String>) {
        self.diags.push(Diagnostic::error("ZC0001", span, format!("invalid Core in `{}`: {}", self.f.name, msg.into())));
    }

    fn function(&mut self) {
        for &p in &self.f.params {
            if p as usize >= self.f.locals.len() {
                self.err(self.f.span, "parameter refers to an unknown local");
                return;
            }
            self.bound[p as usize] = true;
        }
        if !self.f.modes.is_empty() && self.f.modes.len() != self.f.params.len() {
            self.err(self.f.span, "parameter modes do not match the parameters");
        }
        let body = &self.f.body;
        self.block(body);
        if self.f.ret != Ty::Unit && !block_diverges(body) {
            self.diags.push(
                Diagnostic::error("ZC0002", self.f.span, format!("function `{}` may finish without returning a value", self.f.name))
                    .with_help("add an explicit `return` at the end of the function"),
            );
        }
        for r in &self.f.contract.requires {
            self.expr(r, Ctx::Requires);
            if r.ty != Ty::Bool {
                self.err(r.span, "`requires` clause must be bool");
            }
        }
        for e in &self.f.contract.ensures {
            self.expr(e, Ctx::Ensures);
            if e.ty != Ty::Bool {
                self.err(e.span, "`ensures` clause must be bool");
            }
        }
    }

    fn block(&mut self, b: &Block) {
        for s in b {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { var, init } => {
                self.expr(init, Ctx::Body);
                let Some(l) = self.f.locals.get(*var as usize) else {
                    return self.err(s.span, "unknown local");
                };
                if self.bound[*var as usize] {
                    self.err(s.span, format!("local `{}` is bound twice", l.name));
                }
                self.bound[*var as usize] = true;
                if l.ty != init.ty {
                    self.err(s.span, format!("`{}` has type {} but is initialized with {}", l.name, l.ty, init.ty));
                }
            }
            StmtKind::Assign { var, value } => {
                self.expr(value, Ctx::Body);
                let Some(l) = self.f.locals.get(*var as usize) else {
                    return self.err(s.span, "unknown local");
                };
                if !l.mutable {
                    self.err(s.span, format!("`{}` is not mutable", l.name));
                }
                if l.ty != value.ty {
                    self.err(s.span, format!("cannot assign {} to `{}` of type {}", value.ty, l.name, l.ty));
                }
            }
            StmtKind::AssignField { var, path, value } => {
                self.expr(value, Ctx::Body);
                let Some(l) = self.f.locals.get(*var as usize) else {
                    return self.err(s.span, "unknown local");
                };
                if !l.mutable {
                    self.err(s.span, format!("`{}` is not mutable", l.name));
                }
                let mut t = l.ty.clone();
                for &fi in path {
                    match &t {
                        Ty::Struct(sid) => match self.m.structs.get(*sid as usize).and_then(|sd| sd.fields.get(fi as usize)) {
                            Some((_, ft)) => t = ft.clone(),
                            None => return self.err(s.span, "unknown field"),
                        },
                        _ => return self.err(s.span, "field assignment needs a struct"),
                    }
                }
                if t != value.ty {
                    self.err(s.span, format!("cannot assign {} to a field of type {t}", value.ty));
                }
            }
            StmtKind::JsStore { slice, index, value } => {
                self.expr(slice, Ctx::Body);
                self.expr(index, Ctx::Body);
                self.expr(value, Ctx::Body);
                // Bytes only: the prover's memory is an array of bytes.
                if slice.ty != Ty::Slice(Box::new(Ty::Int(IntTy::U8))) {
                    self.err(slice.span, format!("an element store needs a byte slice, found {}", slice.ty));
                }
                if index.ty != Ty::F64 && !index.ty.is_int() {
                    self.err(index.span, "an element store's index must be a number");
                }
                self.want(value, &Ty::Int(IntTy::U8));
            }
            StmtKind::If { cond, then_, else_ } => {
                self.expr(cond, Ctx::Body);
                self.want(cond, &Ty::Bool);
                self.block(then_);
                self.block(else_);
            }
            StmtKind::While { cond, body, step, .. } => {
                self.expr(cond, Ctx::Body);
                self.want(cond, &Ty::Bool);
                self.loop_depth += 1;
                self.block(body);
                self.block(step);
                self.loop_depth -= 1;
            }
            StmtKind::Break | StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.err(s.span, "`break` or `continue` outside a loop");
                }
            }
            StmtKind::Return(e) => match e {
                Some(e) => {
                    self.expr(e, Ctx::Body);
                    if e.ty != self.f.ret {
                        self.err(e.span, format!("returns {} but the function returns {}", e.ty, self.f.ret));
                    }
                }
                None => {
                    if self.f.ret != Ty::Unit {
                        self.err(s.span, "missing return value");
                    }
                }
            },
            StmtKind::Expr(e) => self.expr(e, Ctx::Body),
        }
    }

    fn want(&mut self, e: &Expr, t: &Ty) {
        if &e.ty != t {
            self.err(e.span, format!("expected {t}, found {}", e.ty));
        }
    }

    fn expr(&mut self, e: &Expr, ctx: Ctx) {
        if let ExprKind::Let(v, init, _) = &e.kind {
            self.expr(init, ctx);
            if let Some(b) = self.bound.get_mut(*v as usize) {
                *b = true;
            }
        }
        for c in e.children() {
            if let ExprKind::Let(_, init, _) = &e.kind {
                if std::ptr::eq(c, &**init) {
                    continue;
                }
            }
            self.expr(c, ctx);
        }
        let ty = &e.ty;
        match &e.kind {
            ExprKind::Lit(l) => match (l, ty) {
                (Lit::Unit, Ty::Unit) | (Lit::Bool(_), Ty::Bool) | (Lit::F64(_), Ty::F64) => {}
                (Lit::Int(v), Ty::Int(t)) => {
                    if !t.contains(*v) {
                        self.err(e.span, format!("literal {v} does not fit in {}", t.name()));
                    }
                }
                _ => self.err(e.span, format!("literal does not have type {ty}")),
            },
            ExprKind::Var(v) => match self.f.locals.get(*v as usize) {
                Some(l) => {
                    if &l.ty != ty {
                        self.err(e.span, format!("`{}` has type {} not {ty}", l.name, l.ty));
                    }
                    if ctx == Ctx::Body && !self.bound[*v as usize] {
                        self.err(e.span, format!("`{}` is used before it is bound", l.name));
                    }
                }
                None => self.err(e.span, "unknown local"),
            },
            ExprKind::Unary(op, a) => match op {
                UnOp::Neg => {
                    let ok = a.ty == Ty::F64 || a.ty.as_int().is_some_and(|t| t.signed());
                    if !ok || &a.ty != ty {
                        self.err(e.span, "negation needs a signed integer or f64");
                    }
                }
                UnOp::Not => {
                    self.want(a, &Ty::Bool);
                    self.want(e, &Ty::Bool);
                }
                UnOp::BitNot => {
                    if !a.ty.is_int() || &a.ty != ty {
                        self.err(e.span, "`~` needs an integer");
                    }
                }
            },
            ExprKind::Binary(op, a, b) => {
                if op.is_logic() {
                    self.want(a, &Ty::Bool);
                    self.want(b, &Ty::Bool);
                    self.want(e, &Ty::Bool);
                } else if op.is_comparison() {
                    let ok = a.ty == b.ty
                        && (a.ty.is_numeric() || (matches!(op, BinOp::Eq | BinOp::Ne) && a.ty == Ty::Bool));
                    if !ok {
                        self.err(e.span, format!("cannot compare {} with {}", a.ty, b.ty));
                    }
                    self.want(e, &Ty::Bool);
                } else if matches!(op, BinOp::Shl | BinOp::Shr) {
                    if !a.ty.is_int() || !b.ty.is_int() || &a.ty != ty {
                        self.err(e.span, "shift needs integer operands");
                    }
                } else if op.is_bitwise() {
                    if !a.ty.is_int() || a.ty != b.ty || &a.ty != ty {
                        self.err(e.span, format!("`{}` needs matching integers", op.symbol()));
                    }
                } else if !a.ty.is_numeric() || a.ty != b.ty || &a.ty != ty {
                    self.err(e.span, format!("`{}` needs matching numeric operands, found {} and {}", op.symbol(), a.ty, b.ty));
                }
            }
            ExprKind::Cond(c, a, b) => {
                self.want(c, &Ty::Bool);
                if &a.ty != ty || &b.ty != ty {
                    self.err(e.span, "conditional branches have different types");
                }
            }
            ExprKind::Call(fid, args) => match self.m.functions.get(*fid as usize) {
                Some(callee) => {
                    let ptys = callee.param_tys();
                    if ptys.len() != args.len() {
                        self.err(e.span, format!("`{}` takes {} arguments", callee.name, ptys.len()));
                    } else {
                        for (a, p) in args.iter().zip(&ptys) {
                            if &a.ty != p {
                                self.err(a.span, format!("argument has type {} but `{}` expects {p}", a.ty, callee.name));
                            }
                        }
                    }
                    if &callee.ret != ty {
                        self.err(e.span, "call has the wrong result type");
                    }
                    // An in-out argument must be a mutable place, and two
                    // in-out arguments must not overlap (exclusive borrows).
                    let mut places: Vec<(VarId, Vec<u32>)> = vec![];
                    for (i, a) in args.iter().enumerate() {
                        if callee.mode(i) != ParamMode::InOut {
                            continue;
                        }
                        match place_of(a) {
                            Some((v, path)) => {
                                if !self.f.locals.get(v as usize).is_some_and(|l| l.mutable) {
                                    self.err(a.span, "an in-out argument must be a mutable local");
                                }
                                if places.iter().any(|(pv, pp)| *pv == v && (pp.starts_with(&path) || path.starts_with(pp))) {
                                    self.err(a.span, "two in-out arguments overlap");
                                }
                                places.push((v, path));
                            }
                            None => self.err(a.span, "an in-out argument must be a place"),
                        }
                    }
                    for (i, a) in args.iter().enumerate() {
                        if callee.mode(i) == ParamMode::InOut {
                            continue;
                        }
                        let mut used = vec![];
                        walk_expr(a, &mut |x| {
                            if let ExprKind::Var(v) = x.kind {
                                used.push(v);
                            }
                        });
                        if used.iter().any(|u| places.iter().any(|(pv, _)| pv == u)) {
                            self.err(a.span, "an argument reads a place that is borrowed mutably by the same call");
                        }
                    }
                }
                None => self.err(e.span, "call to an unknown function"),
            },
            ExprKind::Len(a) => {
                if !matches!(a.ty, Ty::Slice(_)) {
                    self.err(e.span, "`len` needs a slice");
                }
                self.want(e, &Ty::Int(IntTy::Usize));
            }
            ExprKind::Index(a, i) | ExprKind::Get(a, i) => {
                self.want(i, &Ty::Int(IntTy::Usize));
                match &a.ty {
                    Ty::Slice(t) => {
                        let expect = if matches!(e.kind, ExprKind::Get(..)) { Ty::option((**t).clone()) } else { (**t).clone() };
                        self.want(e, &expect);
                    }
                    _ => self.err(e.span, "indexing needs a slice"),
                }
            }
            ExprKind::Cast(a) => {
                if !a.ty.is_numeric() || !ty.is_numeric() {
                    self.err(e.span, format!("cannot cast {} to {ty}", a.ty));
                }
            }
            ExprKind::Some(a) => self.want(e, &Ty::option(a.ty.clone())),
            ExprKind::None => {
                if !matches!(ty, Ty::Option(_)) {
                    self.err(e.span, "`None` needs an option type");
                }
            }
            ExprKind::Intrinsic(i, args) => self.intrinsic(*i, args, e),
            ExprKind::StructLit(sid, fields) => match self.m.structs.get(*sid as usize) {
                Some(sd) => {
                    if sd.fields.len() != fields.len() {
                        self.err(e.span, format!("`{}` has {} fields", sd.name, sd.fields.len()));
                    }
                    for (v, (n, t)) in fields.iter().zip(&sd.fields) {
                        if &v.ty != t {
                            self.err(v.span, format!("field `{n}` has type {t}"));
                        }
                    }
                    self.want(e, &Ty::Struct(*sid));
                }
                None => self.err(e.span, "unknown struct"),
            },
            ExprKind::Field(a, idx) => match &a.ty {
                Ty::Struct(sid) => match self.m.structs.get(*sid as usize).and_then(|s| s.fields.get(*idx as usize)) {
                    Some((_, t)) => {
                        let t = t.clone();
                        self.want(e, &t)
                    }
                    None => self.err(e.span, "unknown field"),
                },
                _ => self.err(e.span, "field access needs a struct"),
            },
            ExprKind::Let(v, init, body) => {
                match self.f.locals.get(*v as usize) {
                    Some(l) if l.ty == init.ty => {}
                    _ => self.err(e.span, "let-expression binds a local of the wrong type"),
                }
                if &body.ty != ty {
                    self.err(e.span, "let-expression has the wrong type");
                }
            }
            ExprKind::Result => {
                if ctx != Ctx::Ensures {
                    self.err(e.span, "`result` outside an `ensures` clause");
                }
                let r = self.f.ret.clone();
                self.want(e, &r);
            }
            ExprKind::Old(v) => {
                if ctx != Ctx::Ensures {
                    self.err(e.span, "`old` outside an `ensures` clause");
                }
                if !self.f.params.contains(v) {
                    self.err(e.span, "`old` needs a parameter");
                }
            }
        }
    }

    fn intrinsic(&mut self, i: Intrinsic, args: &[Expr], e: &Expr) {
        use Intrinsic::*;
        let arity = match i {
            JsIndex | WrappingAdd | WrappingSub | WrappingMul | WrappingShl | WrappingShr | SaturatingAdd
            | SaturatingSub | UnwrapOr | F64Min | F64Max => 2,
            SubSlice | JsSubarray => 3,
            _ => 1,
        };
        if args.len() != arity {
            return self.err(e.span, format!("`{}` takes {arity} arguments", i.name()));
        }
        let ok = match i {
            JsIndex => matches!(&args[0].ty, Ty::Slice(t) if e.ty == Ty::option((**t).clone())) && args[1].ty == Ty::F64,
            JsToNumber => matches!(&args[0].ty, Ty::Option(t) if t.is_int()) && e.ty == Ty::F64,
            JsToInt32 => args[0].ty == Ty::F64 && e.ty == Ty::Int(IntTy::I32),
            JsToUint32 => args[0].ty == Ty::F64 && e.ty == Ty::Int(IntTy::U32),
            JsToUint8 => args[0].ty.is_numeric() && e.ty == Ty::Int(IntTy::U8),
            WrappingAdd | WrappingSub | WrappingMul | SaturatingAdd | SaturatingSub => {
                args[0].ty.is_int() && args[0].ty == args[1].ty && e.ty == args[0].ty
            }
            WrappingShl | WrappingShr => args[0].ty.is_int() && args[1].ty == Ty::Int(IntTy::U32) && e.ty == args[0].ty,
            IsSome => matches!(args[0].ty, Ty::Option(_)) && e.ty == Ty::Bool,
            Unwrap => matches!(&args[0].ty, Ty::Option(t) if **t == e.ty),
            UnwrapOr => matches!(&args[0].ty, Ty::Option(t) if **t == e.ty) && args[1].ty == e.ty,
            SliceToVec => matches!((&args[0].ty, &e.ty), (Ty::Slice(a), Ty::Vec(b)) if a == b),
            VecAsSlice => matches!((&args[0].ty, &e.ty), (Ty::Vec(a), Ty::Slice(b)) if a == b),
            SubSlice => {
                matches!(&args[0].ty, Ty::Slice(_))
                    && args[0].ty == e.ty
                    && args[1].ty == Ty::Int(IntTy::Usize)
                    && args[2].ty == Ty::Int(IntTy::Usize)
            }
            JsSubarray => {
                matches!(&args[0].ty, Ty::Slice(_)) && args[0].ty == e.ty && args[1].ty == Ty::F64 && args[2].ty == Ty::F64
            }
            AsciiLower => args[0].ty == Ty::Int(IntTy::U8) && e.ty == Ty::Int(IntTy::U8),
            F64Floor | F64Trunc | F64Abs => args[0].ty == Ty::F64 && e.ty == Ty::F64,
            F64Min | F64Max => args[0].ty == Ty::F64 && args[1].ty == Ty::F64 && e.ty == Ty::F64,
        };
        if !ok {
            let tys: Vec<String> = args.iter().map(|a| a.ty.to_string()).collect();
            self.err(e.span, format!("`{}` cannot take ({}) -> {}", i.name(), tys.join(", "), e.ty));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Body,
    Requires,
    Ensures,
}

/// `x` or `x.f.g`: the local and field path of a place expression.
pub fn place_of(e: &Expr) -> Option<(VarId, Vec<u32>)> {
    match &e.kind {
        ExprKind::Var(v) => Some((*v, vec![])),
        ExprKind::Field(a, i) => {
            let (v, mut p) = place_of(a)?;
            p.push(*i);
            Some((v, p))
        }
        _ => None,
    }
}

/// Conservative: does control never reach the end of this block?
pub fn block_diverges(b: &Block) -> bool {
    b.iter().any(stmt_diverges)
}

fn stmt_diverges(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Return(_) => true,
        StmtKind::If { then_, else_, .. } => block_diverges(then_) && block_diverges(else_),
        // A `break` in the loop's step leaves this loop too (`do … while`).
        StmtKind::While { cond, body, step, .. } => {
            matches!(cond.kind, ExprKind::Lit(Lit::Bool(true))) && !contains_break(body, 0) && !contains_break(step, 0)
        }
        _ => false,
    }
}

fn contains_break(b: &Block, depth: u32) -> bool {
    b.iter().any(|s| match &s.kind {
        StmtKind::Break => depth == 0,
        StmtKind::If { then_, else_, .. } => contains_break(then_, depth) || contains_break(else_, depth),
        StmtKind::While { body, step, .. } => contains_break(body, depth + 1) || contains_break(step, depth + 1),
        _ => false,
    })
}
