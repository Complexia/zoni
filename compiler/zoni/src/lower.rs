//! Typing and lowering of `.zn` syntax to Zoni Core.
//!
//! The frontend owns the rules Core cannot see: names, literal typing,
//! mutability, moves of non-`@copy` structs, borrow shapes at call sites,
//! contract-only forms and declared `mutate(..)` effects. Everything else
//! (traps, allocation, effects, contracts) is Core semantics.

use std::collections::{HashMap, HashSet};

use zoni_core::ir::{self, BinOp as CB, Contract, Effect, ExprKind as K, Function, Intrinsic, Lit, Local, Module, Origin, ParamMode, Stmt as CStmt, StmtKind as SK, StructDef, VarId};
use zoni_core::{Diagnostic, IntTy, Span, Ty};

use crate::ast::{self, BinOp, Clause, ExprKind, Item, StmtKind, TypeExpr, UnOp};

type R<T> = Result<T, ()>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PKind {
    Value,
    Shared,
    MutRef,
}

struct Sig {
    id: u32,
    params: Vec<(String, PKind, Ty)>,
    ret: Ty,
    result: bool,
    /// For `Result<(), E>`: the number of variants of `E`.
    err_variants: Option<usize>,
    span: Span,
}

struct Globals {
    structs: Vec<StructDef>,
    struct_ids: HashMap<String, u32>,
    copy_structs: HashSet<u32>,
    enums: HashMap<String, Vec<String>>,
    aliases: HashMap<String, TypeExpr>,
    consts: HashMap<String, ir::Expr>,
    fns: HashMap<String, Sig>,
}

/// Contract context for an expression.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Body,
    Requires,
    Ensures,
    Invariant,
}

pub struct Lowerer {
    g: Globals,
    pub diags: Vec<Diagnostic>,
    /// Types learned for untyped integer `let`s, by function and local.
    hints: HashMap<(String, VarId), Ty>,
    cur_fn: String,
}

pub fn lower_file(file: &ast::File) -> (Module, Vec<Diagnostic>) {
    let mut lw = Lowerer {
        g: Globals {
            structs: vec![],
            struct_ids: HashMap::new(),
            copy_structs: HashSet::new(),
            enums: HashMap::new(),
            aliases: HashMap::new(),
            consts: HashMap::new(),
            fns: HashMap::new(),
        },
        diags: vec![],
        hints: HashMap::new(),
        cur_fn: String::new(),
    };
    // Pass 1: type names.
    for it in &file.items {
        match it {
            Item::Struct(s) => {
                let id = lw.g.struct_ids.len() as u32;
                if lw.g.struct_ids.insert(s.name.clone(), id).is_some() {
                    lw.err("ZN0107", s.span, format!("`{}` is defined twice", s.name));
                }
                if s.attrs.iter().any(|a| a == "copy") {
                    lw.g.copy_structs.insert(id);
                }
                lw.g.structs.push(StructDef { name: s.name.clone(), fields: vec![], span: s.span });
            }
            Item::Enum(e) => {
                lw.g.enums.insert(e.name.clone(), e.variants.iter().map(|v| v.0.clone()).collect());
            }
            Item::Type(t) => {
                lw.g.aliases.insert(t.name.clone(), t.ty.clone());
            }
            _ => {}
        }
    }
    // Pass 2: struct fields, constants and signatures.
    for it in &file.items {
        if let Item::Struct(s) = it {
            let id = lw.g.struct_ids[&s.name];
            let mut fields = vec![];
            for (f, t, fs) in &s.fields {
                if fields.iter().any(|(n, _): &(String, Ty)| n == f) {
                    lw.err("ZN0107", *fs, format!("field `{f}` is defined twice"));
                }
                if let Ok(t) = lw.ty(t) {
                    if t == Ty::Struct(id) {
                        lw.err("ZN0104", *fs, "a struct cannot contain itself");
                    }
                    fields.push((f.clone(), t));
                }
            }
            lw.g.structs[id as usize].fields = fields;
        }
    }
    for it in &file.items {
        if let Item::Const(c) = it {
            if let Ok(t) = lw.ty(&c.ty) {
                let mut cx = FnCx::new(Ty::Unit, false);
                if let Ok(e) = lw.expr(&mut cx, &c.value, Some(&t), Mode::Body) {
                    if lw.expect_ty(&e, &t).is_ok() {
                        lw.g.consts.insert(c.name.clone(), e);
                    }
                }
            }
        }
    }
    let mut fn_items = vec![];
    for it in &file.items {
        if let Item::Fn(f) = it {
            let id = fn_items.len() as u32;
            let mut params = vec![];
            for p in &f.params {
                let kind = if p.mutable_ref {
                    PKind::MutRef
                } else if p.shared_ref {
                    PKind::Shared
                } else {
                    PKind::Value
                };
                let t = lw.ty(&p.ty).unwrap_or(Ty::Unit);
                if kind != PKind::Value && !matches!(t, Ty::Struct(_)) && !t.is_int() && t != Ty::Bool {
                    lw.err("ZN0104", p.span, "only structs and scalars can be passed by reference");
                }
                params.push((p.name.clone(), kind, t));
            }
            let (ret, result) = match &f.ret {
                None => (Ty::Unit, false),
                Some(t) => lw.ret_ty(t).unwrap_or((Ty::Unit, false)),
            };
            let err_variants = match &f.ret {
                Some(TypeExpr::Generic(n, args, _)) if result && n == "Result" && args.len() == 2 => lw.enum_count(&args[1]),
                _ => None,
            };
            if lw.g.fns.contains_key(&f.name) {
                lw.err("ZN0107", f.span, format!("function `{}` is defined twice", f.name));
            }
            lw.g.fns.insert(f.name.clone(), Sig { id, params, ret, result, err_variants, span: f.span });
            fn_items.push(f);
        }
    }
    let mut functions = vec![];
    for f in fn_items {
        functions.push(lw.function(f));
    }
    let mut result_errors = vec![];
    for f in &file.items {
        if let Item::Fn(f) = f {
            if let Some(TypeExpr::Generic(n, args, _)) = &f.ret {
                if n == "Result" && args.len() == 2 {
                    if let Some(vs) = lw.enum_variants(&args[1]) {
                        result_errors.push((f.name.clone(), vs));
                    }
                }
            }
        }
    }
    let module = Module { name: "zn".into(), structs: lw.g.structs.clone(), functions, result_errors };
    (module, lw.diags)
}

/// Whether a `while` in `b` states a `decreases` measure (a `for` loop's
/// measure is implicit, not stated).
fn ast_states_decreases(b: &ast::Block) -> bool {
    b.iter().any(|s| match &s.kind {
        ast::StmtKind::While { dec, body, .. } => !dec.is_empty() || ast_states_decreases(body),
        ast::StmtKind::For { body, .. } => ast_states_decreases(body),
        ast::StmtKind::If { then_, else_, .. } => ast_states_decreases(then_) || ast_states_decreases(else_),
        _ => false,
    })
}

struct FnCx {
    locals: Vec<Local>,
    scopes: Vec<Vec<(String, VarId)>>,
    /// Parameters and their kinds.
    pkinds: HashMap<VarId, PKind>,
    readonly: HashSet<VarId>,
    moved: HashSet<VarId>,
    /// Variables declared outside the innermost loop, by loop depth.
    loop_outer: Vec<usize>,
    ret: Ty,
    result: bool,
    written: HashMap<VarId, Span>,
    /// Untyped integer `let`s whose type may still be learned from use.
    flexible: HashSet<VarId>,
    /// Names whose declaration failed; uses report nothing more.
    poisoned: HashSet<String>,
    /// Locals holding a `Result` (lowered to `Option<u32>`).
    result_locals: HashSet<VarId>,
}

impl FnCx {
    fn new(ret: Ty, result: bool) -> FnCx {
        FnCx {
            locals: vec![],
            scopes: vec![vec![]],
            pkinds: HashMap::new(),
            readonly: HashSet::new(),
            moved: HashSet::new(),
            loop_outer: vec![],
            ret,
            result,
            written: HashMap::new(),
            flexible: HashSet::new(),
            poisoned: HashSet::new(),
            result_locals: HashSet::new(),
        }
    }
    fn lookup(&self, n: &str) -> Option<VarId> {
        self.scopes.iter().rev().find_map(|s| s.iter().rev().find(|(m, _)| m == n).map(|(_, v)| *v))
    }
    fn declare(&mut self, name: &str, ty: Ty, mutable: bool, span: Span) -> VarId {
        let v = self.locals.len() as VarId;
        self.locals.push(Local { name: name.into(), ty, mutable, span });
        self.scopes.last_mut().unwrap().push((name.into(), v));
        v
    }
}

fn mk(kind: K, ty: Ty, span: Span) -> ir::Expr {
    ir::Expr::new(kind, ty, span)
}

fn not(e: ir::Expr) -> ir::Expr {
    let s = e.span;
    mk(K::Unary(ir::UnOp::Not, Box::new(e)), Ty::Bool, s)
}

fn int_name(t: &Ty) -> String {
    format!("{t}")
}

impl Lowerer {
    fn err(&mut self, code: &'static str, span: Span, msg: impl Into<String>) {
        self.diags.push(Diagnostic::error(code, span, msg));
    }
    fn push(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }

    fn show(&self, t: &Ty) -> String {
        match t {
            Ty::Struct(i) => self.g.structs[*i as usize].name.clone(),
            Ty::Slice(e) => format!("&[{}]", self.show(e)),
            Ty::Option(e) => format!("Option<{}>", self.show(e)),
            Ty::Vec(e) => format!("Vec<{}>", self.show(e)),
            t => int_name(t),
        }
    }

    fn ty(&mut self, t: &TypeExpr) -> R<Ty> {
        self.ty_depth(t, 0)
    }

    fn ty_depth(&mut self, t: &TypeExpr, depth: u32) -> R<Ty> {
        if depth > 32 {
            self.err("ZN0104", t.span(), "type aliases form a cycle");
            return Err(());
        }
        Ok(match t {
            TypeExpr::Unit(_) => Ty::Unit,
            TypeExpr::Slice(e, _) => Ty::slice(self.ty_depth(e, depth + 1)?),
            TypeExpr::Named(n, s) => {
                if let Some(i) = IntTy::from_name(n) {
                    Ty::Int(i)
                } else if n == "bool" {
                    Ty::Bool
                } else if n == "f64" {
                    Ty::F64
                } else if let Some(id) = self.g.struct_ids.get(n) {
                    Ty::Struct(*id)
                } else if self.g.enums.contains_key(n) {
                    Ty::Int(IntTy::U32)
                } else if let Some(a) = self.g.aliases.get(n).cloned() {
                    self.ty_depth(&a, depth + 1)?
                } else {
                    self.err("ZN0101", *s, format!("unknown type `{n}`"));
                    return Err(());
                }
            }
            TypeExpr::Generic(n, args, s) => match (n.as_str(), args.len()) {
                ("Option", 1) => Ty::option(self.ty_depth(&args[0], depth + 1)?),
                ("Vec", 1) => Ty::Vec(Box::new(self.ty_depth(&args[0], depth + 1)?)),
                ("Result", 2) => {
                    self.err("ZN0104", *s, "`Result` is only supported as a function's return type");
                    return Err(());
                }
                _ => {
                    self.err("ZN0101", *s, format!("unknown generic type `{n}` with {} arguments", args.len()));
                    return Err(());
                }
            },
        })
    }

    /// Return types. `Result<(), E>` for a C-like enum `E` lowers to
    /// `Option<u32>`: `Ok(())` is `None`, `Err(e)` is `Some(tag)`.
    fn ret_ty(&mut self, t: &TypeExpr) -> R<(Ty, bool)> {
        if let TypeExpr::Generic(n, args, s) = t {
            if n == "Result" && args.len() == 2 {
                if !matches!(args[0], TypeExpr::Unit(_)) {
                    self.err("ZN0104", *s, "only `Result<(), E>` is supported so far");
                    return Err(());
                }
                let e = self.ty(&args[1])?;
                if e != Ty::Int(IntTy::U32) {
                    self.err("ZN0104", args[1].span(), "the error type of a `Result` must be an enum");
                    return Err(());
                }
                return Ok((Ty::option(Ty::Int(IntTy::U32)), true));
            }
        }
        Ok((self.ty(t)?, false))
    }

    fn enum_count(&self, t: &TypeExpr) -> Option<usize> {
        self.enum_variants(t).map(|v| v.len())
    }

    fn enum_variants(&self, t: &TypeExpr) -> Option<Vec<String>> {
        let mut t = t.clone();
        for _ in 0..32 {
            let TypeExpr::Named(n, _) = &t else { return None };
            if let Some(vs) = self.g.enums.get(n) {
                return Some(vs.iter().map(|v| format!("{n}.{v}")).collect());
            }
            t = self.g.aliases.get(n)?.clone();
        }
        None
    }

    fn expect_ty(&mut self, e: &ir::Expr, t: &Ty) -> R<()> {
        if &e.ty != t {
            let msg = format!("expected `{}`, found `{}`", self.show(t), self.show(&e.ty));
            let mut d = Diagnostic::error("ZN0102", e.span, msg);
            if e.ty.is_numeric() && t.is_numeric() {
                d = d.with_help(format!("convert explicitly with `as {}` (a checked conversion)", self.show(t)));
            }
            self.push(d);
            return Err(());
        }
        Ok(())
    }

    fn is_copy(&self, t: &Ty) -> bool {
        match t {
            Ty::Struct(i) => self.g.copy_structs.contains(i),
            Ty::Option(e) => self.is_copy(e),
            t => t.is_copy(),
        }
    }

    // ---------------------------------------------------------------- functions

    /// Lower a function, re-lowering when untyped integer `let`s learned
    /// their type from a later use (`let n = 0; ...; n < buf.len()`).
    fn function(&mut self, f: &ast::FnItem) -> Function {
        self.cur_fn = f.name.clone();
        let mut known = self.hints.len();
        for _ in 0..4 {
            let before = self.diags.len();
            let out = self.function_once(f);
            if self.hints.len() == known {
                return out;
            }
            known = self.hints.len();
            self.diags.truncate(before);
        }
        self.function_once(f)
    }

    fn is_result(&self, cx: &FnCx, e: &ir::Expr) -> bool {
        match &e.kind {
            K::Call(f, _) => self.g.fns.values().any(|s| s.id == *f && s.result),
            K::Var(v) => cx.result_locals.contains(v),
            // `result` in an `ensures` of a function returning `Result`.
            K::Result => cx.result,
            _ => false,
        }
    }

    fn note_flex(&mut self, cx: &FnCx, e: &ir::Expr, t: &Ty) {
        if let (K::Var(v), Ty::Int(_), Ty::Int(_)) = (&e.kind, &e.ty, t) {
            if e.ty != *t && cx.flexible.contains(v) {
                self.hints.entry((self.cur_fn.clone(), *v)).or_insert_with(|| t.clone());
            }
        }
    }

    fn function_once(&mut self, f: &ast::FnItem) -> Function {
        let errors_before = self.diags.iter().filter(|d| d.is_error()).count();
        let sig = &self.g.fns[&f.name];
        let (ret, result) = (sig.ret.clone(), sig.result);
        let ptys: Vec<(String, PKind, Ty)> = sig.params.clone();
        let mut cx = FnCx::new(ret.clone(), result);
        let mut params = vec![];
        let mut modes = vec![];
        for ((name, kind, t), p) in ptys.iter().zip(&f.params) {
            if cx.lookup(name).is_some() {
                self.err("ZN0107", p.span, format!("parameter `{name}` is declared twice"));
            }
            let v = cx.declare(name, t.clone(), *kind == PKind::MutRef, p.span);
            cx.pkinds.insert(v, *kind);
            params.push(v);
            modes.push(if *kind == PKind::MutRef { ParamMode::InOut } else { ParamMode::Value });
        }
        // Contract.
        let mut contract = Contract { span: f.span, ..Default::default() };
        let mut mutates: Vec<(VarId, Span)> = vec![];
        let mut declared_effects = false;
        let mut effect_list = vec![];
        for c in &f.clauses {
            match c {
                Clause::Requires(e) => {
                    if let Ok(x) = self.bool_expr(&mut cx, e, Mode::Requires) {
                        contract.requires.push(x);
                    }
                }
                Clause::Ensures(e) => {
                    if let Ok(x) = self.bool_expr(&mut cx, e, Mode::Ensures) {
                        contract.ensures.push(x);
                    }
                }
                Clause::Allocations(n, _) => contract.allocations = Some(*n),
                Clause::Decreases(dec, _) => {
                    contract.decreases = self.measure(&mut cx, dec, Mode::Requires);
                    contract.decreases_stated = true;
                }
                Clause::PanicsNever(_) => contract.panics_never = true,
                Clause::Effects(list, _) => {
                    declared_effects = true;
                    for (name, arg, s) in list {
                        match (name.as_str(), arg) {
                            ("alloc", None) => effect_list.push(Effect::Alloc),
                            ("panic", None) => effect_list.push(Effect::Panic),
                            ("mutate", Some(a)) => match &a.kind {
                                ExprKind::Name(n) => match cx.lookup(n) {
                                    Some(v) if cx.pkinds.get(&v) == Some(&PKind::MutRef) => mutates.push((v, *s)),
                                    _ => self.push(
                                        Diagnostic::error("ZN0302", a.span, format!("`mutate({n})` names something that is not a `&mut` parameter"))
                                            .with_help("only `&mut` parameters can be mutated by a function"),
                                    ),
                                },
                                _ => self.err("ZN0302", a.span, "`mutate(..)` takes a parameter name"),
                            },
                            _ => self.push(
                                Diagnostic::error("ZN0302", *s, format!("unknown effect `{name}`"))
                                    .with_help("effects are `alloc`, `panic` and `mutate(param)`"),
                            ),
                        }
                    }
                }
            }
        }
        if declared_effects {
            if !contract.panics_never && !effect_list.contains(&Effect::Panic) {
                // Traps are governed by `panics never`; an effect list only
                // constrains them when it says so.
                effect_list.push(Effect::Panic);
            }
            contract.effects = Some(effect_list);
        }
        // An error tag is always a variant of its enum. Stating it makes the
        // fact available to callers; the proof of each function checks it.
        if let Some(n) = self.g.fns[&f.name].err_variants {
            let sp = f.span;
            let r = ir::Expr::new(K::Result, ret.clone(), sp);
            let some = ir::Expr::intrinsic(Intrinsic::IsSome, vec![r.clone()], Ty::Bool, sp);
            let tag = ir::Expr::intrinsic(Intrinsic::Unwrap, vec![r], Ty::Int(IntTy::U32), sp);
            let lt = ir::Expr::binary(CB::Lt, tag, ir::Expr::lit_int(n as i128, IntTy::U32, sp), Ty::Bool, sp);
            contract.ensures.push(ir::Expr::binary(CB::Or, not(some), lt, Ty::Bool, sp));
            contract.implied += 1;
        }
        // Body.
        let mut body = self.block(&mut cx, &f.body, true);
        contract.decreases_stated |= ast_states_decreases(&f.body);
        let errors_now = self.diags.iter().filter(|d| d.is_error()).count();
        if ret != Ty::Unit && !ir_block_diverges(&body) && errors_now == errors_before {
            let mut d = Diagnostic::error("ZN0304", f.span, format!("`{}` may reach the end of its body without returning a value", f.name));
            if result {
                d = d.with_help("end the body with `Ok(())`");
            }
            self.push(d);
        }
        if ret == Ty::Unit && !ir_block_diverges(&body) {
            body.push(CStmt { kind: SK::Return(None), span: f.span });
        }
        if declared_effects {
            let mut written: Vec<_> = cx.written.iter().map(|(v, s)| (*v, *s)).collect();
            written.sort_by_key(|(v, _)| *v);
            for (v, s) in written {
                if !mutates.iter().any(|(m, _)| *m == v) {
                    let n = cx.locals[v as usize].name.clone();
                    self.push(
                        Diagnostic::error("ZN0302", s, format!("`{}` mutates `{n}`, but its effects do not include `mutate({n})`", f.name))
                            .with_label(f.span, "effects declared here")
                            .with_help(format!("add `mutate({n})` to the effects, or stop writing to `{n}`")),
                    );
                }
            }
        }
        Function {
            name: f.name.clone(),
            params,
            modes,
            ret,
            locals: cx.locals,
            body,
            contract,
            origin: Origin::Zoni,
            exported: f.public,
            span: f.span,
        }
    }

    fn bool_expr(&mut self, cx: &mut FnCx, e: &ast::Expr, mode: Mode) -> R<ir::Expr> {
        let x = self.expr(cx, e, Some(&Ty::Bool), mode)?;
        self.expect_ty(&x, &Ty::Bool)?;
        Ok(x)
    }

    // ---------------------------------------------------------------- statements

    fn block(&mut self, cx: &mut FnCx, b: &ast::Block, fn_body: bool) -> Vec<CStmt> {
        cx.scopes.push(vec![]);
        let mut out = vec![];
        for (i, s) in b.iter().enumerate() {
            let tail = fn_body && i + 1 == b.len();
            if let Ok(mut v) = self.stmt(cx, s, tail) {
                out.append(&mut v);
            }
        }
        cx.scopes.pop();
        out
    }

    fn stmt(&mut self, cx: &mut FnCx, s: &ast::Stmt, tail: bool) -> R<Vec<CStmt>> {
        let sp = s.span;
        let one = |kind| Ok(vec![CStmt { kind, span: sp }]);
        match &s.kind {
            StmtKind::Let { name, mutable, ty, init } => {
                let r = self.let_stmt(cx, name, *mutable, ty.as_ref(), init, sp);
                if r.is_err() {
                    cx.poisoned.insert(name.clone());
                }
                r
            }
            StmtKind::Assign { target, op, value } => self.assign(cx, target, *op, value, sp),

            StmtKind::If { cond, then_, else_ } => {
                let c = self.bool_expr(cx, cond, Mode::Body)?;
                let before = cx.moved.clone();
                let t = self.block(cx, then_, false);
                let after_t = std::mem::replace(&mut cx.moved, before);
                let e = self.block(cx, else_, false);
                cx.moved.extend(after_t);
                one(SK::If { cond: c, then_: t, else_: e })
            }
            StmtKind::While { cond, inv, dec, body } => {
                let c = self.bool_expr(cx, cond, Mode::Body)?;
                let inv = self.invariants(cx, inv);
                let dec = self.measure(cx, dec, Mode::Invariant);
                let b = self.loop_body(cx, body);
                one(SK::While { cond: c, body: b, step: vec![], inv, dec })
            }
            StmtKind::For { var, lo, hi, inv, body } => {
                let (lo_e, hi_e) = if is_untyped_lit(lo) {
                    let h = self.expr(cx, hi, None, Mode::Body)?;
                    let l = self.expr(cx, lo, Some(&h.ty), Mode::Body)?;
                    (l, h)
                } else {
                    let l = self.expr(cx, lo, None, Mode::Body)?;
                    let h = self.expr(cx, hi, Some(&l.ty), Mode::Body)?;
                    (l, h)
                };
                let Some(it) = lo_e.ty.as_int() else {
                    self.err("ZN0102", lo.span, "a `for` range needs integer bounds");
                    return Err(());
                };
                self.expect_ty(&hi_e, &lo_e.ty)?;
                let t = Ty::Int(it);
                cx.scopes.push(vec![]);
                let end = cx.declare(&format!("{var}.end"), t.clone(), false, hi.span);
                let start = cx.declare(&format!("{var}.start"), t.clone(), false, lo.span);
                let iv = cx.declare(var, t.clone(), true, sp);
                cx.readonly.insert(iv);
                let mut invs = self.invariants(cx, inv);
                // The range invariant every `for` loop has, so facts about
                // the counter survive the loop: start <= i and (i <= end or i == start).
                {
                    let (vi, vs, ve) = (ir::Expr::var(iv, t.clone(), sp), ir::Expr::var(start, t.clone(), sp), ir::Expr::var(end, t.clone(), sp));
                    let a = ir::Expr::binary(CB::Le, vs.clone(), vi.clone(), Ty::Bool, sp);
                    let b = ir::Expr::binary(CB::Le, vi.clone(), ve, Ty::Bool, sp);
                    let c = ir::Expr::binary(CB::Eq, vi, vs, Ty::Bool, sp);
                    let bc = ir::Expr::binary(CB::Or, b, c, Ty::Bool, sp);
                    invs.insert(0, ir::Expr::binary(CB::And, a, bc, Ty::Bool, sp));
                }
                let b = self.loop_body(cx, body);
                cx.scopes.pop();
                let ivar = ir::Expr::var(iv, t.clone(), sp);
                let cond = ir::Expr::binary(CB::Lt, ivar.clone(), ir::Expr::var(end, t.clone(), sp), Ty::Bool, sp);
                // `i < end <= MAX` holds whenever the step runs, so the
                // increment cannot wrap.
                let step = ir::Expr::intrinsic(Intrinsic::WrappingAdd, vec![ivar.clone(), ir::Expr::lit_int(1, it, sp)], t.clone(), sp);
                // Every `for` loop terminates: `end - i` (contract arithmetic,
                // so it cannot wrap) shrinks by one per iteration. The prover
                // checks it like a written measure.
                let dec = vec![ir::Expr::binary(CB::Sub, ir::Expr::var(end, t.clone(), sp), ivar, t.clone(), sp)];
                Ok(vec![
                    CStmt { kind: SK::Let { var: end, init: hi_e }, span: sp },
                    CStmt { kind: SK::Let { var: start, init: lo_e }, span: sp },
                    CStmt { kind: SK::Let { var: iv, init: ir::Expr::var(start, t.clone(), sp) }, span: sp },
                    CStmt { kind: SK::While { cond, body: b, step: vec![CStmt { kind: SK::Assign { var: iv, value: step }, span: sp }], inv: invs, dec }, span: sp },
                ])
            }
            StmtKind::Return(e) => {
                let v = self.ret_value(cx, e.as_ref(), sp)?;
                one(SK::Return(v))
            }
            StmtKind::Break | StmtKind::Continue => {
                if cx.loop_outer.is_empty() {
                    self.err("ZN0104", sp, "`break` and `continue` belong inside a loop");
                    return Err(());
                }
                one(if matches!(s.kind, StmtKind::Break) { SK::Break } else { SK::Continue })
            }
            StmtKind::Expr(e) => {
                if tail && cx.ret != Ty::Unit {
                    let v = self.ret_value(cx, Some(e), sp)?;
                    return one(SK::Return(v));
                }
                let x = self.expr(cx, e, None, Mode::Body)?;
                if let K::Call(f, _) = &x.kind {
                    if let Some((name, _)) = self.g.fns.iter().find(|(_, s)| s.id == *f && s.result) {
                        self.push(
                            Diagnostic::warning("ZN0303", e.span, format!("the `Result` of `{name}` is ignored"))
                                .with_help("check it with `.is_ok()` or `.is_err()`, or return it"),
                        );
                    }
                }
                one(SK::Expr(x))
            }
        }
    }

    fn let_stmt(&mut self, cx: &mut FnCx, name: &str, mutable: bool, ty: Option<&TypeExpr>, init: &ast::Expr, sp: Span) -> R<Vec<CStmt>> {
        let next = cx.locals.len() as VarId;
        let flexible = ty.is_none() && is_untyped_lit(init);
        let want = match ty {
            Some(t) => Some(self.ty(t)?),
            None if flexible => self.hints.get(&(self.cur_fn.clone(), next)).cloned(),
            None => None,
        };
        let e = self.expr(cx, init, want.as_ref(), Mode::Body)?;
        if let Some(w) = &want {
            self.note_flex(cx, &e, w);
            self.expect_ty(&e, w)?;
        }
        if e.ty == Ty::Unit {
            self.err("ZN0102", init.span, "this expression has no value");
            return Err(());
        }
        self.consume(cx, &e)?;
        // Temporaries may have been created while lowering `init`.
        let is_result = self.is_result(cx, &e);
        let v = cx.declare(name, e.ty.clone(), mutable, sp);
        if flexible && v == next && want.is_none() {
            cx.flexible.insert(v);
        }
        if is_result {
            cx.result_locals.insert(v);
        }
        Ok(vec![CStmt { kind: SK::Let { var: v, init: e }, span: sp }])
    }

    /// A termination measure: integer clauses (contract semantics).
    fn measure(&mut self, cx: &mut FnCx, dec: &[ast::Expr], mode: Mode) -> Vec<ir::Expr> {
        let mut out = vec![];
        for e in dec {
            if let Ok(x) = self.expr(cx, e, None, mode) {
                if x.ty.is_int() {
                    out.push(x);
                } else {
                    let d = Diagnostic::error("ZN0102", x.span, format!("a `decreases` measure must be an integer, not {}", x.ty));
                    self.push(d);
                }
            }
        }
        out
    }

    fn invariants(&mut self, cx: &mut FnCx, inv: &[ast::Expr]) -> Vec<ir::Expr> {
        inv.iter().filter_map(|e| self.bool_expr(cx, e, Mode::Invariant).ok()).collect()
    }

    fn loop_body(&mut self, cx: &mut FnCx, body: &ast::Block) -> Vec<CStmt> {
        cx.loop_outer.push(cx.locals.len());
        let before = cx.moved.clone();
        let b = self.block(cx, body, false);
        let outer = cx.loop_outer.pop().unwrap();
        let mut fresh: Vec<_> = cx.moved.difference(&before).copied().filter(|v| (*v as usize) < outer).collect();
        fresh.sort();
        for v in fresh {
            let l = &cx.locals[v as usize];
            let d = Diagnostic::error("ZN0203", l.span, format!("`{}` is moved inside a loop, so a later iteration would use a moved value", l.name))
                .with_help(format!("borrow it with `&{}` or `&mut {}` instead, or mark its struct `@copy`", l.name, l.name));
            self.push(d);
        }
        b
    }

    fn ret_value(&mut self, cx: &mut FnCx, e: Option<&ast::Expr>, sp: Span) -> R<Option<ir::Expr>> {
        let ret = cx.ret.clone();
        match e {
            None if ret == Ty::Unit => Ok(None),
            None => {
                self.err("ZN0102", sp, format!("this function returns `{}`; give `return` a value", self.show(&ret)));
                Err(())
            }
            Some(e) => {
                let x = self.expr(cx, e, Some(&ret), Mode::Body)?;
                if ret == Ty::Unit && x.ty == Ty::Unit {
                    return Ok(None);
                }
                self.note_flex(cx, &x, &ret);
                self.expect_ty(&x, &ret)?;
                self.consume(cx, &x)?;
                Ok(Some(x))
            }
        }
    }

    fn assign(&mut self, cx: &mut FnCx, target: &ast::Expr, op: Option<BinOp>, value: &ast::Expr, sp: Span) -> R<Vec<CStmt>> {
        // Resolve the place: a local followed by field names.
        let mut path_names = vec![];
        let mut cur = target;
        loop {
            match &cur.kind {
                ExprKind::Path(base, f) => {
                    path_names.push((f.clone(), cur.span));
                    cur = base;
                }
                ExprKind::Name(_) => break,
                ExprKind::Index(..) => {
                    self.push(
                        Diagnostic::error("ZN0206", target.span, "slices are read-only views; their elements cannot be assigned")
                            .with_help("build the result in a struct field or local instead"),
                    );
                    return Err(());
                }
                _ => {
                    self.err("ZN0104", target.span, "this cannot be assigned to");
                    return Err(());
                }
            }
        }
        path_names.reverse();
        let ExprKind::Name(root) = &cur.kind else { unreachable!() };
        let Some(v) = cx.lookup(root) else {
            self.err("ZN0101", cur.span, format!("unknown variable `{root}`"));
            return Err(());
        };
        let local = cx.locals[v as usize].clone();
        let kind = cx.pkinds.get(&v).copied();
        if cx.readonly.contains(&v) {
            self.err("ZN0201", target.span, format!("the loop variable `{root}` cannot be assigned"));
            return Err(());
        }
        if !local.mutable {
            let d = match kind {
                Some(PKind::Shared) => Diagnostic::error("ZN0201", target.span, format!("`{root}` is a shared borrow (`&`) and cannot be modified"))
                    .with_help(format!("take `{root}: &mut ...` and pass `&mut` at the call sites")),
                Some(PKind::Value) => Diagnostic::error("ZN0201", target.span, format!("the parameter `{root}` is immutable"))
                    .with_help(format!("copy it into a local first: `let mut {root} = {root}`")),
                _ => Diagnostic::error("ZN0201", target.span, format!("`{root}` is immutable"))
                    .with_label(local.span, "declared here")
                    .with_help(format!("declare it with `let mut {root}`")),
            };
            self.push(d);
            return Err(());
        }
        // Field path.
        let mut t = local.ty.clone();
        let mut path = vec![];
        let mut read = ir::Expr::var(v, t.clone(), cur.span);
        for (f, fs) in &path_names {
            let (idx, ft) = self.field(&t, f, *fs)?;
            path.push(idx);
            read = mk(K::Field(Box::new(read), idx), ft.clone(), *fs);
            t = ft;
        }
        let rhs = match op {
            None => {
                let x = self.expr(cx, value, Some(&t), Mode::Body)?;
                self.note_flex(cx, &x, &t);
                self.expect_ty(&x, &t)?;
                self.consume(cx, &x)?;
                x
            }
            Some(op) => {
                let x = self.expr(cx, value, Some(&t), Mode::Body)?;
                self.note_flex(cx, &x, &t);
                let mut w = vec![];
                nested_writes(self.g.fns.values().map(|s| (s.id, s.params.iter().map(|p| p.1).collect::<Vec<_>>())).collect(), &x, &mut w);
                if w.iter().any(|(u, _)| *u == v) {
                    self.push(
                        Diagnostic::error("ZN0205", value.span, format!("the right-hand side modifies `{root}`, which this compound assignment also updates"))
                            .with_help(format!("compute the right-hand side into a local first: `let d = ...; {root} ... d`")),
                    );
                    return Err(());
                }
                self.arith(op, read, x, sp)?
            }
        };
        if kind == Some(PKind::MutRef) {
            cx.written.entry(v).or_insert(sp);
        }
        if path.is_empty() {
            cx.moved.remove(&v);
            Ok(vec![CStmt { kind: SK::Assign { var: v, value: rhs }, span: sp }])
        } else {
            if cx.moved.contains(&v) {
                self.err("ZN0202", sp, format!("`{root}` was moved and cannot be partially assigned"));
                return Err(());
            }
            Ok(vec![CStmt { kind: SK::AssignField { var: v, path, value: rhs }, span: sp }])
        }
    }

    /// Mark a whole non-copy value as moved when it is consumed.
    fn consume(&mut self, cx: &mut FnCx, e: &ir::Expr) -> R<()> {
        if self.is_copy(&e.ty) {
            return Ok(());
        }
        match &e.kind {
            K::Var(v) => {
                let v = *v;
                if let Some(k) = cx.pkinds.get(&v) {
                    if *k != PKind::Value {
                        let n = &cx.locals[v as usize].name;
                        self.push(
                            Diagnostic::error("ZN0204", e.span, format!("cannot move `{n}` out of a borrow"))
                                .with_help(format!("pass it on as `&{n}` or `&mut {n}`, or mark its struct `@copy`")),
                        );
                        return Err(());
                    }
                }
                cx.moved.insert(v);
                Ok(())
            }
            K::Field(..) => {
                self.push(
                    Diagnostic::error("ZN0204", e.span, "cannot move a non-copy value out of a field")
                        .with_help("borrow the field's parts instead, or mark its struct `@copy`"),
                );
                Err(())
            }
            _ => Ok(()),
        }
    }

    fn field(&mut self, t: &Ty, f: &str, span: Span) -> R<(u32, Ty)> {
        let Ty::Struct(id) = t else {
            self.err("ZN0106", span, format!("`{}` has no field `{f}`", self.show(t)));
            return Err(());
        };
        let sd = &self.g.structs[*id as usize];
        match sd.fields.iter().position(|(n, _)| n == f) {
            Some(i) => Ok((i as u32, sd.fields[i].1.clone())),
            None => {
                let names: Vec<_> = sd.fields.iter().map(|(n, _)| format!("`{n}`")).collect();
                let d = Diagnostic::error("ZN0106", span, format!("struct `{}` has no field `{f}`", sd.name)).with_note(format!("its fields are {}", names.join(", ")));
                self.push(d);
                Err(())
            }
        }
    }

    // ---------------------------------------------------------------- expressions

    fn arith(&mut self, op: BinOp, a: ir::Expr, b: ir::Expr, sp: Span) -> R<ir::Expr> {
        let cop = match op {
            BinOp::Add => CB::Add,
            BinOp::Sub => CB::Sub,
            BinOp::Mul => CB::Mul,
            BinOp::Div => CB::Div,
            BinOp::Rem => CB::Rem,
            BinOp::BitAnd => CB::BitAnd,
            BinOp::BitOr => CB::BitOr,
            BinOp::BitXor => CB::BitXor,
            BinOp::Shl => CB::Shl,
            BinOp::Shr => CB::Shr,
            _ => unreachable!(),
        };
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        let bitwise = matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor) || shift;
        if bitwise && !(a.ty.is_int() && b.ty.is_int()) {
            self.err("ZN0102", sp, format!("`{}` needs integer operands", cop.symbol()));
            return Err(());
        }
        if !a.ty.is_numeric() {
            self.err("ZN0102", a.span, format!("`{}` needs numbers, found `{}`", cop.symbol(), self.show(&a.ty)));
            return Err(());
        }
        if !shift {
            self.expect_ty(&b, &a.ty)?;
        }
        let t = a.ty.clone();
        Ok(ir::Expr::binary(cop, a, b, t, sp))
    }

    /// Lower an operand pair so that an untyped literal takes the other
    /// side's type.
    fn pair(&mut self, cx: &mut FnCx, a: &ast::Expr, b: &ast::Expr, want: Option<&Ty>, mode: Mode) -> R<(ir::Expr, ir::Expr)> {
        let (x, y) = if is_untyped_lit(a) && !is_untyped_lit(b) {
            let y = self.expr(cx, b, want, mode)?;
            let x = self.expr(cx, a, Some(&y.ty.clone()), mode)?;
            (x, y)
        } else {
            let x = self.expr(cx, a, want, mode)?;
            let y = self.expr(cx, b, Some(&x.ty.clone()), mode)?;
            (x, y)
        };
        self.note_flex(cx, &x, &y.ty);
        self.note_flex(cx, &y, &x.ty);
        if let Some(w) = want {
            self.note_flex(cx, &x, w);
        }
        Ok((x, y))
    }

    fn expr(&mut self, cx: &mut FnCx, e: &ast::Expr, want: Option<&Ty>, mode: Mode) -> R<ir::Expr> {
        self.expr_in(cx, e, want, mode, false)
    }

    fn expr_in(&mut self, cx: &mut FnCx, e: &ast::Expr, want: Option<&Ty>, mode: Mode, old: bool) -> R<ir::Expr> {
        let sp = e.span;
        let contract = mode != Mode::Body;
        match &e.kind {
            ExprKind::Int(v) => match want {
                Some(Ty::F64) => Ok(ir::Expr::lit_f64(*v as f64, sp)),
                Some(Ty::Int(t)) => {
                    if !t.contains(*v) {
                        self.err("ZN0103", sp, format!("`{v}` does not fit in `{}`", t.name()));
                        return Err(());
                    }
                    Ok(ir::Expr::lit_int(*v, *t, sp))
                }
                _ => {
                    if !IntTy::I64.contains(*v) {
                        self.err("ZN0103", sp, format!("`{v}` does not fit in `i64`; annotate its type"));
                        return Err(());
                    }
                    Ok(ir::Expr::lit_int(*v, IntTy::I64, sp))
                }
            },
            ExprKind::Float(f) => Ok(ir::Expr::lit_f64(*f, sp)),
            ExprKind::Bool(b) => Ok(ir::Expr::lit_bool(*b, sp)),
            ExprKind::Unit => Ok(mk(K::Lit(Lit::Unit), Ty::Unit, sp)),
            ExprKind::Name(n) => {
                if let Some(v) = cx.lookup(n) {
                    let l = &cx.locals[v as usize];
                    if cx.moved.contains(&v) {
                        let d = Diagnostic::error("ZN0202", sp, format!("`{n}` is used after it was moved"))
                            .with_label(l.span, "declared here")
                            .with_help(format!("borrow it with `&{n}` where it is passed on, or mark its struct `@copy`"));
                        self.push(d);
                        return Err(());
                    }
                    let t = l.ty.clone();
                    if old {
                        if !cx.pkinds.contains_key(&v) {
                            self.err("ZN0301", sp, "`old(..)` can only refer to parameters");
                            return Err(());
                        }
                        return Ok(mk(K::Old(v), t, sp));
                    }
                    return Ok(ir::Expr::var(v, t, sp));
                }
                match n.as_str() {
                    "result" | "success" | "failure" => {
                        if mode != Mode::Ensures {
                            self.err("ZN0301", sp, format!("`{n}` is only meaningful in an `ensures` clause"));
                            return Err(());
                        }
                        let r = mk(K::Result, cx.ret.clone(), sp);
                        if n == "result" {
                            return Ok(r);
                        }
                        if !cx.result {
                            self.err("ZN0301", sp, format!("`{n}` needs a function that returns `Result`"));
                            return Err(());
                        }
                        let is_err = ir::Expr::intrinsic(Intrinsic::IsSome, vec![r], Ty::Bool, sp);
                        Ok(if n == "failure" { is_err } else { not(is_err) })
                    }
                    "None" => match want {
                        Some(t @ Ty::Option(_)) => Ok(mk(K::None, t.clone(), sp)),
                        _ => {
                            self.err("ZN0102", sp, "cannot tell which `Option` this `None` is; annotate the type");
                            Err(())
                        }
                    },
                    _ => {
                        if let Some(c) = self.g.consts.get(n) {
                            let mut c = c.clone();
                            c.span = sp;
                            return Ok(c);
                        }
                        if !cx.poisoned.contains(n) {
                            self.err("ZN0101", sp, format!("unknown name `{n}`"));
                        }
                        Err(())
                    }
                }
            }
            ExprKind::Path(base, f) => {
                if let ExprKind::Name(bn) = &base.kind {
                    if cx.lookup(bn).is_none() {
                        if let Some(vs) = self.g.enums.get(bn) {
                            return match vs.iter().position(|v| v == f) {
                                Some(i) => Ok(ir::Expr::lit_int(i as i128, IntTy::U32, sp)),
                                None => {
                                    self.err("ZN0106", sp, format!("enum `{bn}` has no variant `{f}`"));
                                    Err(())
                                }
                            };
                        }
                        if let Ok(Ty::Int(t)) = self.quiet_ty(bn) {
                            return match f.as_str() {
                                "max" => Ok(ir::Expr::lit_int(t.max_value(), t, sp)),
                                "min" => Ok(ir::Expr::lit_int(t.min_value(), t, sp)),
                                "bits" => Ok(ir::Expr::lit_int(t.bits() as i128, IntTy::U32, sp)),
                                _ => {
                                    self.err("ZN0106", sp, format!("`{bn}` has no constant `{f}`; try `max`, `min` or `bits`"));
                                    Err(())
                                }
                            };
                        }
                    }
                }
                let b = self.expr_in(cx, base, None, mode, old)?;
                let (idx, ft) = self.field(&b.ty, f, sp)?;
                Ok(mk(K::Field(Box::new(b), idx), ft, sp))
            }
            ExprKind::Call(callee, args) => {
                let ExprKind::Name(name) = &callee.kind else {
                    self.err("ZN0104", callee.span, "only named functions can be called");
                    return Err(());
                };
                self.call(cx, name, args, want, mode, old, sp)
            }
            ExprKind::Method(recv, m, args) => self.method(cx, recv, m, args, want, mode, old, sp),
            ExprKind::Index(a, i) => {
                let a = self.expr_in(cx, a, None, mode, old)?;
                let a = self.as_slice(a)?;
                let i = self.expr_in(cx, i, Some(&Ty::Int(IntTy::Usize)), mode, old)?;
                self.expect_ty(&i, &Ty::Int(IntTy::Usize))?;
                let Ty::Slice(t) = a.ty.clone() else { unreachable!() };
                Ok(mk(K::Index(Box::new(a), Box::new(i)), *t, sp))
            }
            ExprKind::Unary(UnOp::Neg, a) if matches!(a.kind, ExprKind::Int(_)) => {
                // A negative literal: `-128` fits in i8 although 128 does not.
                let ExprKind::Int(v) = a.kind else { unreachable!() };
                let lit = ast::Expr { kind: ExprKind::Int(-v), span: sp };
                match want {
                    Some(Ty::Int(t)) if !t.signed() => {
                        self.err("ZN0103", sp, format!("cannot negate an unsigned `{}`", t.name()));
                        Err(())
                    }
                    _ => self.expr_in(cx, &lit, want, mode, old),
                }
            }
            ExprKind::Unary(op, a) => {
                let x = self.expr_in(cx, a, want, mode, old)?;
                match op {
                    UnOp::Not => {
                        self.expect_ty(&x, &Ty::Bool)?;
                        Ok(not(x))
                    }
                    UnOp::Neg => {
                        if let (K::Lit(Lit::Int(v)), Ty::Int(t)) = (&x.kind, &x.ty) {
                            // Fold so that `-128` fits in i8.
                            if !t.signed() {
                                self.err("ZN0103", sp, format!("cannot negate an unsigned `{}`", t.name()));
                                return Err(());
                            }
                            return Ok(ir::Expr::lit_int(-v, *t, sp));
                        }
                        if !x.ty.is_numeric() || x.ty.as_int().is_some_and(|t| !t.signed()) {
                            self.err("ZN0102", sp, format!("cannot negate `{}`", self.show(&x.ty)));
                            return Err(());
                        }
                        let t = x.ty.clone();
                        Ok(mk(K::Unary(ir::UnOp::Neg, Box::new(x)), t, sp))
                    }
                    UnOp::BitNot => {
                        if !x.ty.is_int() {
                            self.err("ZN0102", sp, "`~` needs an integer");
                            return Err(());
                        }
                        let t = x.ty.clone();
                        Ok(mk(K::Unary(ir::UnOp::BitNot, Box::new(x)), t, sp))
                    }
                }
            }
            ExprKind::Binary(op, a, b) => {
                match op {
                    BinOp::And | BinOp::Or | BinOp::Implies | BinOp::Iff => {
                        if matches!(op, BinOp::Implies | BinOp::Iff) && !contract {
                            self.err("ZN0301", sp, format!("`{}` is a contract operator", if *op == BinOp::Implies { "implies" } else { "iff" }));
                            return Err(());
                        }
                        let x = self.expr_in(cx, a, Some(&Ty::Bool), mode, old)?;
                        self.expect_ty(&x, &Ty::Bool)?;
                        let y = self.expr_in(cx, b, Some(&Ty::Bool), mode, old)?;
                        self.expect_ty(&y, &Ty::Bool)?;
                        Ok(match op {
                            BinOp::And => ir::Expr::binary(CB::And, x, y, Ty::Bool, sp),
                            BinOp::Or => ir::Expr::binary(CB::Or, x, y, Ty::Bool, sp),
                            BinOp::Implies => ir::Expr::binary(CB::Or, not(x), y, Ty::Bool, sp),
                            _ => ir::Expr::binary(CB::Eq, x, y, Ty::Bool, sp),
                        })
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let (x, y) = self.pair_in(cx, a, b, None, mode, old)?;
                        self.expect_ty(&y, &x.ty)?;
                        let eq = matches!(op, BinOp::Eq | BinOp::Ne);
                        if !(x.ty.is_numeric() || (eq && x.ty == Ty::Bool)) {
                            let mut d = Diagnostic::error("ZN0102", sp, format!("cannot compare values of type `{}`", self.show(&x.ty)));
                            if matches!(x.ty, Ty::Struct(_)) && contract {
                                d = d.with_help("compare fields, or use `unchanged(..)` in an `ensures` clause");
                            }
                            self.push(d);
                            return Err(());
                        }
                        let cop = match op {
                            BinOp::Eq => CB::Eq,
                            BinOp::Ne => CB::Ne,
                            BinOp::Lt => CB::Lt,
                            BinOp::Le => CB::Le,
                            BinOp::Gt => CB::Gt,
                            _ => CB::Ge,
                        };
                        Ok(ir::Expr::binary(cop, x, y, Ty::Bool, sp))
                    }
                    _ => {
                        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
                        let (x, y) = if shift {
                            let x = self.expr_in(cx, a, want, mode, old)?;
                            let y = self.expr_in(cx, b, Some(&Ty::Int(IntTy::U32)), mode, old)?;
                            (x, y)
                        } else {
                            self.pair_in(cx, a, b, want, mode, old)?
                        };
                        self.arith(*op, x, y, sp)
                    }
                }
            }
            ExprKind::Cast(a, t) => {
                let t = self.ty(t)?;
                if !t.is_numeric() {
                    self.err("ZN0102", sp, "`as` converts between numeric types only");
                    return Err(());
                }
                let x = self.expr_in(cx, a, Some(&t), mode, old)?;
                if !x.ty.is_numeric() {
                    self.err("ZN0102", sp, format!("cannot convert `{}` with `as`", self.show(&x.ty)));
                    return Err(());
                }
                if x.ty == t {
                    return Ok(x);
                }
                Ok(ir::Expr::cast(x, t, sp))
            }
            ExprKind::Ref(..) => {
                self.push(
                    Diagnostic::error("ZN0205", sp, "borrows (`&x`, `&mut x`) are only allowed as call arguments")
                        .with_help("pass the borrow directly to the function that needs it"),
                );
                Err(())
            }
            ExprKind::StructLit(name, fields) => {
                let Some(&id) = self.g.struct_ids.get(name) else {
                    self.err("ZN0101", sp, format!("unknown struct `{name}`"));
                    return Err(());
                };
                let defs = self.g.structs[id as usize].fields.clone();
                let mut vals: Vec<Option<ir::Expr>> = vec![None; defs.len()];
                // Evaluate in source order, bind in declaration order.
                let mut stmts = vec![];
                for (f, v, fs) in fields {
                    let Some(i) = defs.iter().position(|(n, _)| n == f) else {
                        self.field(&Ty::Struct(id), f, *fs)?;
                        unreachable!()
                    };
                    if vals[i].is_some() {
                        self.err("ZN0107", *fs, format!("field `{f}` is given twice"));
                        return Err(());
                    }
                    let x = self.expr_in(cx, v, Some(&defs[i].1), mode, old)?;
                    self.expect_ty(&x, &defs[i].1)?;
                    self.consume(cx, &x)?;
                    vals[i] = Some(x.clone());
                    stmts.push((i, x));
                }
                let missing: Vec<_> = defs.iter().zip(&vals).filter(|(_, v)| v.is_none()).map(|((n, _), _)| format!("`{n}`")).collect();
                if !missing.is_empty() {
                    self.err("ZN0106", sp, format!("missing fields {} in `{name}`", missing.join(", ")));
                    return Err(());
                }
                let in_order = stmts.iter().enumerate().all(|(k, (i, _))| k == *i);
                if in_order {
                    return Ok(mk(K::StructLit(id, vals.into_iter().map(Option::unwrap).collect()), Ty::Struct(id), sp));
                }
                // Bind fields given out of order to temporaries so effects
                // keep source order.
                let mut temps = vec![None; defs.len()];
                let mut binds = vec![];
                for (i, x) in stmts {
                    let v = cx.locals.len() as VarId;
                    cx.locals.push(Local { name: format!("{name}.{}", defs[i].0), ty: x.ty.clone(), mutable: false, span: x.span });
                    temps[i] = Some(ir::Expr::var(v, x.ty.clone(), x.span));
                    binds.push((v, x));
                }
                let mut out = mk(K::StructLit(id, temps.into_iter().map(Option::unwrap).collect()), Ty::Struct(id), sp);
                for (v, x) in binds.into_iter().rev() {
                    out = mk(K::Let(v, Box::new(x), Box::new(out)), Ty::Struct(id), sp);
                }
                Ok(out)
            }
            ExprKind::If(c, a, b) => {
                let c = self.expr_in(cx, c, Some(&Ty::Bool), mode, old)?;
                self.expect_ty(&c, &Ty::Bool)?;
                let (x, y) = self.pair_in(cx, a, b, want, mode, old)?;
                self.expect_ty(&y, &x.ty)?;
                let t = x.ty.clone();
                Ok(mk(K::Cond(Box::new(c), Box::new(x), Box::new(y)), t, sp))
            }
        }
    }

    fn pair_in(&mut self, cx: &mut FnCx, a: &ast::Expr, b: &ast::Expr, want: Option<&Ty>, mode: Mode, old: bool) -> R<(ir::Expr, ir::Expr)> {
        if !old {
            return self.pair(cx, a, b, want, mode);
        }
        if is_untyped_lit(a) && !is_untyped_lit(b) {
            let y = self.expr_in(cx, b, want, mode, old)?;
            let x = self.expr_in(cx, a, Some(&y.ty.clone()), mode, old)?;
            Ok((x, y))
        } else {
            let x = self.expr_in(cx, a, want, mode, old)?;
            let y = self.expr_in(cx, b, Some(&x.ty.clone()), mode, old)?;
            Ok((x, y))
        }
    }

    fn quiet_ty(&mut self, n: &str) -> R<Ty> {
        if let Some(i) = IntTy::from_name(n) {
            return Ok(Ty::Int(i));
        }
        match self.g.aliases.get(n).cloned() {
            Some(a) => {
                let before = self.diags.len();
                let r = self.ty(&a);
                self.diags.truncate(before);
                r
            }
            None => Err(()),
        }
    }

    fn as_slice(&mut self, a: ir::Expr) -> R<ir::Expr> {
        match a.ty.clone() {
            Ty::Slice(_) => Ok(a),
            Ty::Vec(t) => {
                let s = a.span;
                Ok(ir::Expr::intrinsic(Intrinsic::VecAsSlice, vec![a], Ty::slice(*t), s))
            }
            t => {
                self.err("ZN0102", a.span, format!("expected a slice, found `{}`", self.show(&t)));
                Err(())
            }
        }
    }

    /// Field-wise equality between two values of the same type.
    /// The first part of `t` that `unchanged(..)` cannot compare.
    fn incomparable(&self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Struct(id) => self.g.structs[*id as usize].fields.iter().find_map(|(_, ft)| self.incomparable(ft)),
            Ty::Option(inner) => self.incomparable(inner),
            Ty::Bool => None,
            t if t.is_numeric() => None,
            t => Some(t.clone()),
        }
    }

    fn deep_eq(&self, a: ir::Expr, b: ir::Expr, sp: Span) -> ir::Expr {
        match a.ty.clone() {
            Ty::Struct(id) => {
                let fields = self.g.structs[id as usize].fields.clone();
                let mut acc = ir::Expr::lit_bool(true, sp);
                for (i, (_, ft)) in fields.iter().enumerate() {
                    let fa = mk(K::Field(Box::new(a.clone()), i as u32), ft.clone(), sp);
                    let fb = mk(K::Field(Box::new(b.clone()), i as u32), ft.clone(), sp);
                    let eq = self.deep_eq(fa, fb, sp);
                    acc = if i == 0 { eq } else { ir::Expr::binary(CB::And, acc, eq, Ty::Bool, sp) };
                }
                acc
            }
            Ty::Option(t) => {
                // Both `None`, or both `Some` with equal payloads.
                let sa = ir::Expr::intrinsic(Intrinsic::IsSome, vec![a.clone()], Ty::Bool, sp);
                let sb = ir::Expr::intrinsic(Intrinsic::IsSome, vec![b.clone()], Ty::Bool, sp);
                let ua = ir::Expr::intrinsic(Intrinsic::Unwrap, vec![a], (*t).clone(), sp);
                let ub = ir::Expr::intrinsic(Intrinsic::Unwrap, vec![b], (*t).clone(), sp);
                let inner = self.deep_eq(ua, ub, sp);
                let both = ir::Expr::binary(CB::And, sb.clone(), inner, Ty::Bool, sp);
                mk(K::Cond(Box::new(sa), Box::new(both), Box::new(not(sb))), Ty::Bool, sp)
            }
            _ => ir::Expr::binary(CB::Eq, a, b, Ty::Bool, sp),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn call(&mut self, cx: &mut FnCx, name: &str, args: &[ast::Expr], want: Option<&Ty>, mode: Mode, old: bool, sp: Span) -> R<ir::Expr> {
        let arity = |lw: &mut Lowerer, n: usize| -> R<()> {
            if args.len() != n {
                lw.err("ZN0105", sp, format!("`{name}` takes {n} argument{}, found {}", if n == 1 { "" } else { "s" }, args.len()));
                return Err(());
            }
            Ok(())
        };
        match name {
            "Some" => {
                arity(self, 1)?;
                let inner = match want {
                    Some(Ty::Option(t)) => Some((**t).clone()),
                    _ => None,
                };
                let x = self.expr_in(cx, &args[0], inner.as_ref(), mode, old)?;
                self.consume(cx, &x)?;
                let t = Ty::option(x.ty.clone());
                return Ok(mk(K::Some(Box::new(x)), t, sp));
            }
            "Ok" | "Err" => {
                if !cx.result {
                    self.err("ZN0102", sp, format!("`{name}(..)` needs a function that returns `Result`"));
                    return Err(());
                }
                arity(self, 1)?;
                let t = cx.ret.clone();
                if name == "Ok" {
                    if !matches!(args[0].kind, ExprKind::Unit) {
                        self.err("ZN0104", args[0].span, "only `Ok(())` is supported so far");
                        return Err(());
                    }
                    return Ok(mk(K::None, t, sp));
                }
                let x = self.expr_in(cx, &args[0], Some(&Ty::Int(IntTy::U32)), mode, old)?;
                self.expect_ty(&x, &Ty::Int(IntTy::U32))?;
                return Ok(mk(K::Some(Box::new(x)), t, sp));
            }
            "old" => {
                if mode != Mode::Ensures {
                    self.err("ZN0301", sp, "`old(..)` is only meaningful in an `ensures` clause");
                    return Err(());
                }
                arity(self, 1)?;
                return self.expr_in(cx, &args[0], want, mode, true);
            }
            "unchanged" => {
                if mode != Mode::Ensures {
                    self.err("ZN0301", sp, "`unchanged(..)` is only meaningful in an `ensures` clause");
                    return Err(());
                }
                let mut acc: Option<ir::Expr> = None;
                for a in args {
                    let now = self.expr_in(cx, a, None, mode, false)?;
                    let then = self.expr_in(cx, a, None, mode, true)?;
                    if let Some(bad) = self.incomparable(&now.ty) {
                        self.err("ZN0102", a.span, format!("`unchanged(..)` cannot compare values of type `{}`", self.show(&bad)));
                        return Err(());
                    }
                    let eq = self.deep_eq(now, then, a.span);
                    acc = Some(match acc {
                        None => eq,
                        Some(p) => ir::Expr::binary(CB::And, p, eq, Ty::Bool, sp),
                    });
                }
                return Ok(acc.unwrap_or_else(|| ir::Expr::lit_bool(true, sp)));
            }
            _ => {}
        }
        let Some(sig) = self.g.fns.get(name) else {
            self.err("ZN0101", sp, format!("unknown function `{name}`"));
            return Err(());
        };
        let (id, params, ret, fspan) = (sig.id, sig.params.clone(), sig.ret.clone(), sig.span);
        if mode != Mode::Body && params.iter().any(|(_, k, _)| *k == PKind::MutRef) {
            self.push(
                Diagnostic::error("ZN0301", sp, format!("contracts cannot call `{name}`, which takes `&mut` parameters"))
                    .with_help("contract clauses must not change anything; call a read-only helper instead"),
            );
            return Err(());
        }
        if args.len() != params.len() {
            let d = Diagnostic::error("ZN0105", sp, format!("`{name}` takes {} arguments, found {}", params.len(), args.len())).with_label(fspan, "defined here");
            self.push(d);
            return Err(());
        }
        let mut out = vec![];
        let mut places: Vec<(VarId, Vec<u32>, Span)> = vec![];
        let mut reads: Vec<(VarId, Span)> = vec![];
        for (a, (pname, kind, pt)) in args.iter().zip(&params) {
            match kind {
                PKind::MutRef => {
                    let ExprKind::Ref(true, inner) = &a.kind else {
                        self.push(
                            Diagnostic::error("ZN0205", a.span, format!("`{name}` borrows `{pname}` mutably"))
                                .with_help(format!("pass `&mut {}`", snippet_name(a))),
                        );
                        return Err(());
                    };
                    let x = self.expr_in(cx, inner, None, mode, old)?;
                    self.expect_ty(&x, pt)?;
                    let Some((v, path)) = zoni_core::check::place_of(&x) else {
                        self.err("ZN0205", a.span, "`&mut` needs a variable or a field of one");
                        return Err(());
                    };
                    let l = &cx.locals[v as usize];
                    if !l.mutable || cx.readonly.contains(&v) {
                        let n = l.name.clone();
                        let d = Diagnostic::error("ZN0201", a.span, format!("cannot borrow `{n}` mutably; it is immutable"))
                            .with_help(format!("declare it with `let mut {n}`"));
                        self.push(d);
                        return Err(());
                    }
                    if let Some((_, _, other)) = places.iter().find(|(pv, pp, _)| *pv == v && (pp.starts_with(&path) || path.starts_with(pp))) {
                        let n = cx.locals[v as usize].name.clone();
                        let d = Diagnostic::error("ZN0205", a.span, format!("`{n}` is borrowed mutably twice in one call"))
                            .with_label(*other, "first mutable borrow")
                            .with_help("pass two distinct values; a function that needs the same value twice should take it once");
                        self.push(d);
                        return Err(());
                    }
                    if cx.pkinds.get(&v) == Some(&PKind::MutRef) {
                        cx.written.entry(v).or_insert(a.span);
                    }
                    places.push((v, path, a.span));
                    out.push(x);
                }
                PKind::Shared => {
                    let ExprKind::Ref(false, inner) = &a.kind else {
                        let d = Diagnostic::error("ZN0206", a.span, format!("`{name}` borrows `{pname}`")).with_help(format!("pass `&{}`", snippet_name(a)));
                        self.push(d);
                        return Err(());
                    };
                    let x = self.expr_in(cx, inner, Some(pt), mode, old)?;
                    self.expect_ty(&x, pt)?;
                    collect_vars(&x, &mut reads);
                    out.push(x);
                }
                PKind::Value => {
                    if let ExprKind::Ref(m, _) = &a.kind {
                        let d = Diagnostic::error("ZN0206", a.span, format!("`{name}` takes `{pname}` by value, not as {}", if *m { "`&mut`" } else { "`&`" }))
                            .with_help("remove the `&`");
                        self.push(d);
                        return Err(());
                    }
                    let x = self.expr_in(cx, a, Some(pt), mode, old)?;
                    self.note_flex(cx, &x, pt);
                    self.expect_ty(&x, pt)?;
                    if mode == Mode::Body {
                        self.consume(cx, &x)?;
                    }
                    collect_vars(&x, &mut reads);
                    out.push(x);
                }
            }
        }
        // An argument that mutates a place through a nested call must not
        // race with another argument that reads or writes that place: the
        // copy-in/copy-out model would disagree with pointer semantics.
        let per_arg: Vec<(Vec<(VarId, Span)>, Vec<(VarId, Span)>)> = out
            .iter()
            .map(|x| {
                let mut w = vec![];
                nested_writes(self.g.fns.values().map(|s| (s.id, s.params.iter().map(|p| p.1).collect::<Vec<_>>())).collect(), x, &mut w);
                let mut r = vec![];
                collect_vars(x, &mut r);
                (w, r)
            })
            .collect();
        for (i, (wi, _)) in per_arg.iter().enumerate() {
            for (j, (wj, rj)) in per_arg.iter().enumerate() {
                if i == j {
                    continue;
                }
                if let Some((v, s)) = wi.iter().find(|(v, _)| rj.iter().any(|(u, _)| u == v) || wj.iter().any(|(u, _)| u == v)) {
                    let n = cx.locals[*v as usize].name.clone();
                    let d = Diagnostic::error("ZN0205", *s, format!("`{n}` is modified by one argument of `{name}` and used by another"))
                        .with_help(format!("compute that argument into a local before the call, so the order of effects on `{n}` is explicit"));
                    self.push(d);
                    return Err(());
                }
            }
        }
        for (v, s) in reads {
            if let Some((_, _, other)) = places.iter().find(|(pv, _, _)| *pv == v) {
                let n = cx.locals[v as usize].name.clone();
                let d = Diagnostic::error("ZN0205", s, format!("`{n}` is read here while the same call borrows it mutably"))
                    .with_label(*other, "mutable borrow")
                    .with_help(format!("copy what you need from `{n}` into a local before the call"));
                self.push(d);
                return Err(());
            }
        }
        let _ = want;
        Ok(mk(K::Call(id, out), ret, sp))
    }

    #[allow(clippy::too_many_arguments)]
    fn method(&mut self, cx: &mut FnCx, recv: &ast::Expr, m: &str, args: &[ast::Expr], want: Option<&Ty>, mode: Mode, old: bool, sp: Span) -> R<ir::Expr> {
        let r = self.expr_in(cx, recv, None, mode, old)?;
        let n = args.len();
        let need = |lw: &mut Lowerer, k: usize| -> R<()> {
            if n != k {
                lw.err("ZN0105", sp, format!("`.{m}()` takes {k} argument{}, found {n}", if k == 1 { "" } else { "s" }));
                return Err(());
            }
            Ok(())
        };
        let rt = r.ty.clone();
        let usize_t = Ty::Int(IntTy::Usize);
        if self.is_result(cx, &r) {
            need(self, 0)?;
            let some = ir::Expr::intrinsic(Intrinsic::IsSome, vec![r.clone()], Ty::Bool, sp);
            return match m {
                "is_ok" => Ok(not(some)),
                "is_err" => Ok(some),
                "unwrap_err" => Ok(ir::Expr::intrinsic(Intrinsic::Unwrap, vec![r], Ty::Int(IntTy::U32), sp)),
                _ => {
                    self.push(
                        Diagnostic::error("ZN0106", sp, format!("`Result` has no method `{m}`"))
                            .with_help("use `.is_ok()`, `.is_err()` or `.unwrap_err()` (which traps on `Ok`)"),
                    );
                    Err(())
                }
            };
        }
        match (m, &rt) {
            ("len", Ty::Slice(_) | Ty::Vec(_)) => {
                need(self, 0)?;
                let s = self.as_slice(r)?;
                Ok(mk(K::Len(Box::new(s)), usize_t, sp))
            }
            ("get", Ty::Slice(_) | Ty::Vec(_)) => {
                need(self, 1)?;
                let s = self.as_slice(r)?;
                let Ty::Slice(t) = s.ty.clone() else { unreachable!() };
                let i = self.expr_in(cx, &args[0], Some(&usize_t), mode, old)?;
                self.expect_ty(&i, &usize_t)?;
                Ok(mk(K::Get(Box::new(s), Box::new(i)), Ty::option(*t), sp))
            }
            ("subslice", Ty::Slice(_) | Ty::Vec(_)) => {
                need(self, 2)?;
                let s = self.as_slice(r)?;
                let t = s.ty.clone();
                let lo = self.expr_in(cx, &args[0], Some(&usize_t), mode, old)?;
                self.expect_ty(&lo, &usize_t)?;
                let hi = self.expr_in(cx, &args[1], Some(&usize_t), mode, old)?;
                self.expect_ty(&hi, &usize_t)?;
                Ok(ir::Expr::intrinsic(Intrinsic::SubSlice, vec![s, lo, hi], t, sp))
            }
            ("to_vec", Ty::Slice(t)) => {
                need(self, 0)?;
                let t = Ty::Vec(t.clone());
                Ok(ir::Expr::intrinsic(Intrinsic::SliceToVec, vec![r], t, sp))
            }
            ("as_slice", Ty::Vec(t)) => {
                need(self, 0)?;
                let t = Ty::slice((**t).clone());
                Ok(ir::Expr::intrinsic(Intrinsic::VecAsSlice, vec![r], t, sp))
            }
            ("is_some" | "is_none" | "is_err" | "is_ok", Ty::Option(_)) => {
                need(self, 0)?;
                let some = ir::Expr::intrinsic(Intrinsic::IsSome, vec![r], Ty::Bool, sp);
                Ok(if matches!(m, "is_some" | "is_err") { some } else { not(some) })
            }
            ("unwrap", Ty::Option(t)) => {
                need(self, 0)?;
                let t = (**t).clone();
                Ok(ir::Expr::intrinsic(Intrinsic::Unwrap, vec![r], t, sp))
            }
            ("unwrap_or", Ty::Option(t)) => {
                need(self, 1)?;
                let t = (**t).clone();
                let d = self.expr_in(cx, &args[0], Some(&t), mode, old)?;
                self.expect_ty(&d, &t)?;
                Ok(ir::Expr::intrinsic(Intrinsic::UnwrapOr, vec![r, d], t, sp))
            }
            ("to_ascii_lowercase", Ty::Int(IntTy::U8)) => {
                need(self, 0)?;
                Ok(ir::Expr::intrinsic(Intrinsic::AsciiLower, vec![r], rt, sp))
            }
            ("wrapping_add" | "wrapping_sub" | "wrapping_mul" | "saturating_add" | "saturating_sub", Ty::Int(_)) => {
                need(self, 1)?;
                let b = self.expr_in(cx, &args[0], Some(&rt), mode, old)?;
                self.expect_ty(&b, &rt)?;
                let i = match m {
                    "wrapping_add" => Intrinsic::WrappingAdd,
                    "wrapping_sub" => Intrinsic::WrappingSub,
                    "wrapping_mul" => Intrinsic::WrappingMul,
                    "saturating_add" => Intrinsic::SaturatingAdd,
                    _ => Intrinsic::SaturatingSub,
                };
                Ok(ir::Expr::intrinsic(i, vec![r, b], rt, sp))
            }
            ("wrapping_shl" | "wrapping_shr", Ty::Int(_)) => {
                need(self, 1)?;
                let u = Ty::Int(IntTy::U32);
                let b = self.expr_in(cx, &args[0], Some(&u), mode, old)?;
                self.expect_ty(&b, &u)?;
                let i = if m == "wrapping_shl" { Intrinsic::WrappingShl } else { Intrinsic::WrappingShr };
                Ok(ir::Expr::intrinsic(i, vec![r, b], rt, sp))
            }
            _ => {
                let _ = want;
                self.err("ZN0106", sp, format!("`{}` has no method `{m}`", self.show(&rt)));
                Err(())
            }
        }
    }
}

fn snippet_name(e: &ast::Expr) -> String {
    match &e.kind {
        ExprKind::Name(n) => n.clone(),
        ExprKind::Path(b, f) => format!("{}.{f}", snippet_name(b)),
        ExprKind::Ref(_, b) => snippet_name(b),
        _ => "..".into(),
    }
}

/// Roots of places written through `&mut` arguments of calls inside `e`.
fn nested_writes(sigs: Vec<(u32, Vec<PKind>)>, e: &ir::Expr, out: &mut Vec<(VarId, Span)>) {
    ir::walk_expr(e, &mut |x| {
        if let K::Call(f, args) = &x.kind {
            if let Some((_, kinds)) = sigs.iter().find(|(id, _)| id == f) {
                for (a, k) in args.iter().zip(kinds) {
                    if *k == PKind::MutRef {
                        if let Some((v, _)) = zoni_core::check::place_of(a) {
                            out.push((v, a.span));
                        }
                    }
                }
            }
        }
    });
}

fn collect_vars(e: &ir::Expr, out: &mut Vec<(VarId, Span)>) {
    ir::walk_expr(e, &mut |x| {
        if let K::Var(v) = x.kind {
            out.push((v, x.span));
        }
    });
}

fn is_untyped_lit(e: &ast::Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) => true,
        ExprKind::Unary(UnOp::Neg | UnOp::BitNot, a) => is_untyped_lit(a),
        ExprKind::Binary(op, a, b) if !matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::And | BinOp::Or | BinOp::Implies | BinOp::Iff) => {
            is_untyped_lit(a) && is_untyped_lit(b)
        }
        _ => false,
    }
}

fn ir_block_diverges(b: &[CStmt]) -> bool {
    zoni_core::check::block_diverges(&b.to_vec())
}
