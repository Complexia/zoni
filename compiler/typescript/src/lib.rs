//! Zoni TypeScript: an opt-in route from `.ts` functions to Zoni Core.
//!
//! A function opts in with a `"use native"` directive. Everything else in the
//! file is left to the existing TypeScript toolchain. An opted-in function is
//! either translated into Core with its JavaScript meaning intact, or rejected
//! with a source location and a reason. The rules are in
//! `docs/TYPESCRIPT_SUBSET.md`.
//!
//! Two principles shape the translation:
//!
//! * **TypeScript types are not evidence.** `bytes[i]` has static type
//!   `number` but evaluates to `undefined` when `i` is out of range, so the
//!   translation tracks the run-time type (`ByteOrUndefined`). Type assertions
//!   (`as`, `!`) change nothing at run time and are ignored.
//! * **Preserve observable behavior.** Numbers are IEEE doubles, bitwise
//!   operators go through ToInt32/ToUint32, and evaluation is left to right.
//!   Faster integer code is an optimization that must be justified by a proof
//!   (see `zoni-codegen`'s number lowering), never assumed by the frontend.

use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{self, Expression, Statement};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};
use zoni_core::ir::*;
use zoni_core::{Diagnostic, IntTy, SourceFile, Span, Ty};

mod diagnostics;
pub use diagnostics::codes;

/// The result of translating one TypeScript file.
pub struct Lowered {
    pub module: Module,
    pub diagnostics: Vec<Diagnostic>,
    /// Top-level functions without `"use native"`, left to the JS toolchain.
    pub skipped: Vec<String>,
}

impl Lowered {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.is_error())
    }
}

/// The run-time type of a TypeScript value in the native subset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TsTy {
    Number,
    Boolean,
    /// `Uint8Array`, passed as a borrowed view.
    Bytes,
    /// `number | undefined`.
    NumberOrUndefined,
    /// The result of reading `bytes[i]`: a byte, or `undefined` out of range.
    ByteOrUndefined,
    /// The `undefined` literal.
    Undefined,
    Void,
}

impl TsTy {
    pub fn core(self) -> Ty {
        match self {
            TsTy::Number => Ty::F64,
            TsTy::Boolean => Ty::Bool,
            TsTy::Bytes => Ty::slice(Ty::Int(IntTy::U8)),
            TsTy::NumberOrUndefined => Ty::option(Ty::F64),
            TsTy::ByteOrUndefined => Ty::option(Ty::Int(IntTy::U8)),
            TsTy::Undefined | TsTy::Void => Ty::Unit,
        }
    }
    pub fn describe(self) -> &'static str {
        match self {
            TsTy::Number => "number",
            TsTy::Boolean => "boolean",
            TsTy::Bytes => "Uint8Array",
            TsTy::NumberOrUndefined => "number | undefined",
            TsTy::ByteOrUndefined => "number | undefined (an element read)",
            TsTy::Undefined => "undefined",
            TsTy::Void => "void",
        }
    }
}

#[derive(Clone)]
struct Sig {
    id: FnId,
    params: Vec<TsTy>,
    ret: TsTy,
}

/// Translate every `"use native"` function in `file`.
pub fn lower(file: &SourceFile) -> Lowered {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &file.text, SourceType::ts()).parse();
    let mut diags = vec![];
    for d in ret.diagnostics.iter() {
        let span = d.labels.first().map(|l| Span::new(l.offset() as u32, (l.offset() + l.len()) as u32)).unwrap_or_default();
        diags.push(Diagnostic::error(codes::PARSE, span, format!("TypeScript syntax error: {}", d.message)));
    }
    let mut module = Module { name: file.name.clone(), ..Default::default() };
    if !diags.is_empty() {
        return Lowered { module, diagnostics: diags, skipped: vec![] };
    }

    // Collect top-level functions.
    let mut fns: Vec<(&ast::Function, bool)> = vec![];
    for stmt in &ret.program.body {
        match stmt {
            Statement::FunctionDeclaration(f) => fns.push((f, false)),
            Statement::ExportDeclaration(e) => {
                if let ast::Declaration::FunctionDeclaration(f) = &e.declaration {
                    fns.push((f, true));
                }
            }
            _ => {}
        }
    }

    let mut lw = Lowerer { file, diags, sigs: HashMap::new(), non_native: HashSet::new() };
    let mut skipped = vec![];
    let mut native: Vec<(&ast::Function, bool)> = vec![];
    for (f, exported) in fns {
        let name = f.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_default();
        if is_native(f) {
            native.push((f, exported));
        } else {
            lw.non_native.insert(name.clone());
            skipped.push(name);
        }
    }

    // Signatures first so that functions can call each other in any order.
    for (i, (f, _)) in native.iter().enumerate() {
        let name = f.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_default();
        if let Some(sig) = lw.signature(f, i as FnId) {
            if lw.sigs.insert(name.clone(), sig).is_some() {
                lw.diags.push(Diagnostic::error(codes::DUPLICATE, sp(f.span), format!("`{name}` is declared twice")));
            }
        }
    }
    if lw.diags.iter().any(|d| d.is_error()) {
        return Lowered { module, diagnostics: lw.diags, skipped };
    }
    for (f, exported) in &native {
        if let Some(func) = lw.function(f, *exported) {
            module.functions.push(func);
        }
    }
    let ok = !lw.diags.iter().any(|d| d.is_error());
    if ok {
        lw.diags.extend(zoni_core::check::check_module(&module));
    }
    Lowered { module, diagnostics: lw.diags, skipped }
}

fn is_native(f: &ast::Function) -> bool {
    f.body.as_ref().is_some_and(|b| b.directives.iter().any(|d| d.directive.as_str() == "use native"))
}

fn sp(s: oxc_span::Span) -> Span {
    Span::new(s.start, s.end)
}

struct Lowerer<'s> {
    file: &'s SourceFile,
    diags: Vec<Diagnostic>,
    sigs: HashMap<String, Sig>,
    non_native: HashSet<String>,
}

#[derive(Clone, Copy)]
struct Binding {
    var: VarId,
    ty: TsTy,
    mutable: bool,
}

#[derive(Default)]
struct Scope {
    names: HashMap<String, Binding>,
    /// Names declared later in this block: using one now is a TDZ error in
    /// JavaScript, so we reject it rather than resolve to an outer binding.
    pending: HashSet<String>,
    /// Names whose declaration failed: uses are not reported again.
    poisoned: HashSet<String>,
}

struct FnCx {
    name: String,
    locals: Vec<Local>,
    scopes: Vec<Scope>,
    ret: TsTy,
    /// Statements hoisted ahead of the statement being lowered.
    pre: Vec<Stmt>,
    /// Inside a short-circuit or conditional operand, where hoisting would
    /// change how often an expression runs.
    conditional_depth: u32,
    loop_depth: u32,
    /// While lowering an `ensures` clause: the type of `result`.
    result_ty: Option<TsTy>,
    /// Bindings known not to be `undefined` here (TypeScript's narrowing).
    narrowed: Vec<Narrow>,
    /// Narrowing established by the statement just lowered, for the rest
    /// of its block.
    narrowed_after: Vec<Narrow>,
    /// `"invariant .."` directives already read by their loop.
    invariants_seen: HashSet<u32>,
}

/// A `number | undefined` binding narrowed to `number` by a test such as
/// `x !== undefined`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Narrow {
    Var(VarId),
    Result,
}

type TExpr = (Expr, TsTy);

impl Lowerer<'_> {
    fn err(&mut self, code: &'static str, span: oxc_span::Span, msg: impl Into<String>) -> Option<()> {
        self.diags.push(Diagnostic::error(code, sp(span), msg));
        None
    }
    fn unsupported(&mut self, span: oxc_span::Span, what: &str) -> Option<()> {
        self.diags.push(
            Diagnostic::error(codes::UNSUPPORTED, sp(span), format!("{what} is not supported in a \"use native\" function"))
                .with_note("the native subset is listed in docs/TYPESCRIPT_SUBSET.md")
                .with_help("move this code outside the native function, or rewrite it with supported constructs"),
        );
        None
    }

    fn parse_type(&mut self, t: &ast::TSType, allow_void: bool) -> Option<TsTy> {
        use ast::TSType as T;
        match t {
            T::TSNumberKeyword(_) => Some(TsTy::Number),
            T::TSBooleanKeyword(_) => Some(TsTy::Boolean),
            T::TSVoidKeyword(_) if allow_void => Some(TsTy::Void),
            T::TSParenthesizedType(p) => self.parse_type(&p.type_annotation, allow_void),
            T::TSTypeReference(r) => {
                if let ast::TSTypeName::IdentifierReference(id) = &r.type_name {
                    if id.name.as_str() == "Uint8Array" && r.type_arguments.is_none() {
                        return Some(TsTy::Bytes);
                    }
                }
                self.unsupported(r.span, &format!("the type `{}`", self.file.snippet(sp(r.span))))?;
                None
            }
            T::TSUnionType(u) => {
                let mut has_num = false;
                let mut has_undef = false;
                for m in &u.types {
                    match m {
                        T::TSNumberKeyword(_) => has_num = true,
                        T::TSUndefinedKeyword(_) => has_undef = true,
                        _ => {
                            self.unsupported(m.span(), &format!("the type `{}` in a union", self.file.snippet(sp(m.span()))))?;
                        }
                    }
                }
                if has_num && has_undef {
                    Some(TsTy::NumberOrUndefined)
                } else {
                    self.unsupported(u.span, "this union type")?;
                    None
                }
            }
            other => {
                self.unsupported(other.span(), &format!("the type `{}`", self.file.snippet(sp(other.span()))))?;
                None
            }
        }
    }

    fn signature(&mut self, f: &ast::Function, id: FnId) -> Option<Sig> {
        let name = f.id.as_ref().map(|i| i.name.as_str()).unwrap_or("<anonymous>");
        if f.generator || f.r#async {
            self.unsupported(f.span, "an async or generator function")?;
        }
        if f.type_parameters.is_some() {
            self.unsupported(f.span, "a generic function")?;
        }
        if f.params.rest.is_some() {
            self.unsupported(f.params.span, "a rest parameter")?;
        }
        let mut params = vec![];
        for p in &f.params.items {
            if p.initializer.is_some() || p.optional {
                self.unsupported(p.span, "an optional or default parameter")?;
            }
            if !matches!(p.pattern, ast::BindingPattern::BindingIdentifier(_)) {
                self.unsupported(p.span, "a destructuring parameter")?;
            }
            let Some(ann) = &p.type_annotation else {
                self.err(codes::MISSING_TYPE, p.span, format!("parameter of `{name}` needs a type annotation"))?;
                return None;
            };
            let t = self.parse_type(&ann.type_annotation, false)?;
            params.push(t);
        }
        let ret = match &f.return_type {
            Some(r) => self.parse_type(&r.type_annotation, true)?,
            None => {
                self.err(codes::MISSING_TYPE, f.span, format!("`{name}` needs a return type annotation"))?;
                return None;
            }
        };
        Some(Sig { id, params, ret })
    }

    fn function(&mut self, f: &ast::Function, exported: bool) -> Option<Function> {
        let name = f.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_default();
        let sig = self.sigs.get(&name)?.clone();
        let mut cx = FnCx {
            name: name.clone(),
            locals: vec![],
            scopes: vec![Scope::default()],
            ret: sig.ret,
            pre: vec![],
            conditional_depth: 0,
            loop_depth: 0,
            result_ty: None,
            narrowed: vec![],
            narrowed_after: vec![],
            invariants_seen: HashSet::new(),
        };
        let mut params = vec![];
        for (p, t) in f.params.items.iter().zip(&sig.params) {
            let ast::BindingPattern::BindingIdentifier(id) = &p.pattern else { unreachable!() };
            let v = new_local(&mut cx, id.name.as_str(), *t, true, sp(id.span));
            params.push(v);
        }
        let body = f.body.as_ref()?;
        let contract = self.contract(&mut cx, &body.directives, &params, sig.ret)?;
        let mut stmts = self.block(&mut cx, &body.statements)?;
        // Falling off the end returns `undefined`.
        if !zoni_core::check::block_diverges(&stmts) {
            let end = Span::new(body.span.end.saturating_sub(1), body.span.end);
            match sig.ret {
                TsTy::Void => stmts.push(Stmt { kind: StmtKind::Return(None), span: end }),
                TsTy::NumberOrUndefined => stmts.push(Stmt {
                    kind: StmtKind::Return(Some(Expr::new(ExprKind::None, Ty::option(Ty::F64), end))),
                    span: end,
                }),
                _ => {
                    self.diags.push(
                        Diagnostic::error(
                            codes::MISSING_RETURN,
                            sp(f.span),
                            format!("`{name}` can reach its end without returning, which yields `undefined`"),
                        )
                        .with_help(format!(
                            "add a final `return`, or declare the return type as `{} | undefined`",
                            sig.ret.describe()
                        )),
                    );
                    return None;
                }
            }
        }
        Some(Function {
            name,
            modes: vec![ParamMode::Value; params.len()],
            params,
            ret: sig.ret.core(),
            locals: cx.locals,
            body: stmts,
            contract,
            origin: Origin::TypeScript,
            exported,
            span: sp(f.span),
        })
    }

    /// Read the contract directives that follow `"use native"`:
    /// `"allocations N"`, `"effects { alloc, panic }"`, `"panics never"`,
    /// `"requires <expr>"` and `"ensures <expr>"`. Contract expressions are
    /// TypeScript expressions over the parameters (their values on entry)
    /// and, in `ensures`, `result`.
    fn contract(&mut self, cx: &mut FnCx, directives: &[ast::Directive], params: &[VarId], ret: TsTy) -> Option<Contract> {
        let mut c = Contract::default();
        let mut ok = true;
        for d in directives {
            let lit = d.expression.span;
            let start = lit.start as usize + 1;
            let end = (lit.end as usize).saturating_sub(1).max(start);
            let text = &self.file.text[start..end];
            let text_trim = text.trim();
            let _lead = text.len() - text.trim_start().len();
            let span = sp(d.span);
            if text_trim == "use native" {
                c.span = span;
                continue;
            }
            let (word, rest) = text_trim.split_once(char::is_whitespace).unwrap_or((text_trim, ""));
            let rest_offset = rest.as_ptr() as usize - self.file.text.as_ptr() as usize;
            match word {
                "allocations" => match rest.trim().parse::<u64>() {
                    Ok(n) => c.allocations = Some(n),
                    Err(_) => {
                        self.err(codes::CONTRACT, d.span, "`allocations` needs a whole number, as in \"allocations 0\"");
                        ok = false;
                    }
                },
                "panics" if rest.trim() == "never" => c.panics_never = true,
                "effects" => {
                    let inner = rest.trim().trim_start_matches('{').trim_end_matches('}');
                    let mut effs = vec![];
                    for e in inner.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                        match e {
                            "alloc" => effs.push(Effect::Alloc),
                            "panic" => effs.push(Effect::Panic),
                            other => {
                                self.err(codes::CONTRACT, d.span, format!("unknown effect `{other}` (known: alloc, panic)"));
                                ok = false;
                            }
                        }
                    }
                    c.effects = Some(effs);
                }
                "requires" | "ensures" => {
                    let is_ensures = word == "ensures";
                    // Parse the clause in place so spans point into the file.
                    let mut padded = " ".repeat(rest_offset);
                    padded.push_str(rest);
                    let allocator = Allocator::default();
                    let parsed = Parser::new(&allocator, &padded, SourceType::ts()).parse_expression();
                    let expr = match parsed {
                        Ok(e) => e,
                        Err(_) => {
                            self.err(codes::CONTRACT, d.span, format!("cannot parse the `{word}` clause as an expression"));
                            ok = false;
                            continue;
                        }
                    };
                    cx.result_ty = is_ensures.then_some(ret);
                    cx.conditional_depth += 1;
                    let lowered = self.expr(cx, &expr);
                    cx.conditional_depth -= 1;
                    cx.result_ty = None;
                    let Some(lowered) = lowered else {
                        ok = false;
                        continue;
                    };
                    let Some(mut b) = self.truthy(cx, lowered) else {
                        ok = false;
                        continue;
                    };
                    if is_ensures {
                        old_params(&mut b, params);
                        c.ensures.push(b);
                    } else {
                        c.requires.push(b);
                    }
                }
                _ => {
                    self.diags.push(
                        Diagnostic::warning(codes::CONTRACT, span, format!("unknown directive \"{text_trim}\" is ignored"))
                            .with_note("contract directives: allocations N, effects { .. }, panics never, requires <expr>, ensures <expr>"),
                    );
                }
            }
        }
        ok.then_some(c)
    }

    // ---- statements -------------------------------------------------------

    fn block(&mut self, cx: &mut FnCx, stmts: &[Statement]) -> Option<Block> {
        let mut scope = Scope::default();
        for s in stmts {
            if let Statement::VariableDeclaration(d) = s {
                for decl in &d.declarations {
                    if let ast::BindingPattern::BindingIdentifier(id) = &decl.id {
                        scope.pending.insert(id.name.as_str().to_string());
                    }
                }
            }
        }
        cx.scopes.push(scope);
        let mut out = vec![];
        let mut ok = true;
        let mark = cx.narrowed.len();
        for s in stmts {
            let r = self.stmt(cx, s);
            cx.narrowed.append(&mut cx.narrowed_after);
            match r {
                Some(mut b) => {
                    out.append(&mut cx.pre);
                    out.append(&mut b);
                }
                None => {
                    cx.pre.clear();
                    ok = false;
                    if let Statement::VariableDeclaration(d) = s {
                        let scope = cx.scopes.last_mut().unwrap();
                        for decl in &d.declarations {
                            if let ast::BindingPattern::BindingIdentifier(id) = &decl.id {
                                let n = id.name.as_str().to_string();
                                if scope.pending.remove(&n) {
                                    scope.poisoned.insert(n);
                                }
                            }
                        }
                    }
                }
            }
        }
        cx.narrowed.truncate(mark);
        cx.scopes.pop();
        ok.then_some(out)
    }

    /// The bindings narrowed to `number` when `e` evaluates to `when`.
    /// `x === undefined` (`Some((x, true))`) or `x !== undefined`
    /// (`Some((x, false))`), for a binding that TypeScript narrows: a
    /// `const`, or `result` in an `ensures` clause.
    fn narrowings(&mut self, cx: &FnCx, e: &Expression, when: bool) -> Vec<Narrow> {
        let e = e.without_parentheses();
        match e {
            Expression::LogicalExpression(l) if (l.operator == ast::LogicalOperator::And) == when && l.operator != ast::LogicalOperator::Coalesce => {
                let mut v = self.narrowings(cx, &l.left, when);
                v.extend(self.narrowings(cx, &l.right, when));
                v
            }
            Expression::UnaryExpression(u) if u.operator == ast::UnaryOperator::LogicalNot => self.narrowings(cx, &u.argument, !when),
            _ => match self.undefined_test(cx, e) {
                Some((t, eq)) if eq != when => vec![t],
                _ => vec![],
            },
        }
    }

    fn undefined_test(&mut self, cx: &FnCx, e: &Expression) -> Option<(Narrow, bool)> {
        use ast::BinaryOperator as B;
        let e = e.without_parentheses();
        let Expression::BinaryExpression(b) = e else { return None };
        let eq = match b.operator {
            B::StrictEquality | B::Equality => true,
            B::StrictInequality | B::Inequality => false,
            _ => return None,
        };
        // The global `undefined`, unless a local shadows it.
        let shadowed = cx.scopes.iter().any(|s| s.names.contains_key("undefined") || s.pending.contains("undefined"));
        let is_undef = |x: &Expression| !shadowed && matches!(x.without_parentheses(), Expression::Identifier(id) if id.name == "undefined");
        let other = if is_undef(&b.right) {
            &b.left
        } else if is_undef(&b.left) {
            &b.right
        } else {
            return None;
        };
        let Expression::Identifier(id) = other.without_parentheses() else { return None };
        let name = id.name.as_str();
        let maybe = |t: TsTy| matches!(t, TsTy::NumberOrUndefined | TsTy::ByteOrUndefined);
        for scope in cx.scopes.iter().rev() {
            if let Some(b) = scope.names.get(name) {
                return (!b.mutable && maybe(b.ty)).then_some((Narrow::Var(b.var), eq));
            }
            if scope.pending.contains(name) {
                return None;
            }
        }
        match (name, cx.result_ty) {
            ("result", Some(t)) if maybe(t) => Some((Narrow::Result, eq)),
            _ => None,
        }
    }

    fn sub_block(&mut self, cx: &mut FnCx, s: &Statement) -> Option<Block> {
        match s {
            Statement::BlockStatement(b) => self.block(cx, &b.body),
            other => self.block(cx, std::slice::from_ref(other)),
        }
    }

    fn stmt(&mut self, cx: &mut FnCx, s: &Statement) -> Option<Block> {
        let span = sp(s.span());
        let one = |kind| Some(vec![Stmt { kind, span }]);
        match s {
            Statement::EmptyStatement(_) => Some(vec![]),
            Statement::BlockStatement(b) => self.block(cx, &b.body),
            Statement::VariableDeclaration(d) => self.var_decl(cx, d),
            Statement::ExpressionStatement(e) if invariant_text(&e.expression).is_some() => {
                if !cx.invariants_seen.contains(&e.span.start) {
                    self.err(codes::CONTRACT, e.span, "an `invariant` directive must come first in a loop body")?;
                }
                Some(vec![])
            }
            Statement::ExpressionStatement(e) => self.expr_stmt(cx, &e.expression),
            Statement::ReturnStatement(r) => {
                let value = match &r.argument {
                    None => None,
                    Some(e) => Some(self.expr(cx, e)?),
                };
                let ret = cx.ret;
                let e = match (ret, value) {
                    (TsTy::Void, None) => None,
                    (TsTy::Void, Some((e, TsTy::Undefined))) => {
                        let _ = e;
                        None
                    }
                    (TsTy::NumberOrUndefined, None) => Some(Expr::new(ExprKind::None, ret.core(), span)),
                    (_, Some(v)) => Some(self.coerce(cx, v, ret, span)?),
                    (_, None) => {
                        self.err(codes::TYPE, s.span(), format!("`return;` yields `undefined`, but `{}` returns {}", cx.name, ret.describe()))?;
                        None
                    }
                };
                one(StmtKind::Return(e))
            }
            Statement::IfStatement(i) => {
                let cond = self.expr(cx, &i.test)?;
                let cond = self.truthy(cx, cond)?;
                let (yes, no) = (self.narrowings(cx, &i.test, true), self.narrowings(cx, &i.test, false));
                let mark = cx.narrowed.len();
                cx.narrowed.extend(yes.iter().copied());
                let then_ = self.sub_block(cx, &i.consequent);
                cx.narrowed.truncate(mark);
                cx.narrowed.extend(no.iter().copied());
                let else_ = match &i.alternate {
                    Some(a) => self.sub_block(cx, a),
                    None => Some(vec![]),
                };
                cx.narrowed.truncate(mark);
                let (then_, else_) = (then_?, else_?);
                // `if (x === undefined) return ..`: `x` is a number after it.
                if always_exits(&i.consequent) {
                    cx.narrowed_after.extend(no);
                } else if i.alternate.as_ref().is_some_and(always_exits) {
                    cx.narrowed_after.extend(yes);
                }
                one(StmtKind::If { cond, then_, else_ })
            }
            Statement::WhileStatement(w) => {
                let inv = self.loop_invariants(cx, &w.body)?;
                let cond = self.loop_cond(cx, &w.test)?;
                cx.loop_depth += 1;
                let body = self.sub_block(cx, &w.body);
                cx.loop_depth -= 1;
                one(StmtKind::While { cond, body: body?, step: vec![], inv })
            }
            Statement::DoWhileStatement(w) => {
                // do { body } while (c)  ==>  while (true) { body } step { if (!c) break }
                let inv = self.loop_invariants(cx, &w.body)?;
                cx.loop_depth += 1;
                let body = self.sub_block(cx, &w.body);
                let c = self.loop_cond(cx, &w.test);
                cx.loop_depth -= 1;
                let (body, c) = (body?, c?);
                let not_c = Expr::new(ExprKind::Unary(UnOp::Not, Box::new(c)), Ty::Bool, span);
                let step = vec![Stmt {
                    kind: StmtKind::If { cond: not_c, then_: vec![Stmt { kind: StmtKind::Break, span }], else_: vec![] },
                    span,
                }];
                one(StmtKind::While { cond: Expr::lit_bool(true, span), body, step, inv })
            }
            Statement::ForStatement(f) => {
                cx.scopes.push(Scope::default());
                let r = self.for_stmt(cx, f, span);
                cx.scopes.pop();
                r
            }
            Statement::BreakStatement(b) => {
                if b.label.is_some() {
                    self.unsupported(b.span, "a labeled `break`")?;
                }
                one(StmtKind::Break)
            }
            Statement::ContinueStatement(c) => {
                if c.label.is_some() {
                    self.unsupported(c.span, "a labeled `continue`")?;
                }
                one(StmtKind::Continue)
            }
            Statement::SwitchStatement(x) => self.unsupported(x.span, "`switch`").map(|_| vec![]),
            Statement::ThrowStatement(x) => self.unsupported(x.span, "`throw`").map(|_| vec![]),
            Statement::TryStatement(x) => self.unsupported(x.span, "`try`").map(|_| vec![]),
            Statement::ForInStatement(x) => self.unsupported(x.span, "`for...in`").map(|_| vec![]),
            Statement::ForOfStatement(x) => self.unsupported(x.span, "`for...of`").map(|_| vec![]),
            Statement::LabeledStatement(x) => self.unsupported(x.span, "a labeled statement").map(|_| vec![]),
            Statement::FunctionDeclaration(x) => self.unsupported(x.span, "a nested function").map(|_| vec![]),
            other => self.unsupported(other.span(), "this statement").map(|_| vec![]),
        }
    }

    /// `"invariant <expr>"` directives at the start of a loop body: facts
    /// that hold each time the loop is about to test its condition.
    fn loop_invariants(&mut self, cx: &mut FnCx, body: &Statement) -> Option<Vec<Expr>> {
        let Statement::BlockStatement(b) = body else { return Some(vec![]) };
        let mut out = vec![];
        for st in &b.body {
            let Statement::ExpressionStatement(e) = st else { break };
            let Some((text, offset)) = invariant_text(&e.expression) else { break };
            cx.invariants_seen.insert(e.span.start);
            out.push(self.clause(cx, text, offset as usize, e.span, "invariant")?);
        }
        Some(out)
    }

    /// Parse and lower a contract clause written in a string at `offset`
    /// in the file, so diagnostics point into the string.
    fn clause(&mut self, cx: &mut FnCx, text: &str, offset: usize, span: oxc_span::Span, word: &str) -> Option<Expr> {
        let mut padded = " ".repeat(offset);
        padded.push_str(text);
        let allocator = Allocator::default();
        let Ok(expr) = Parser::new(&allocator, &padded, SourceType::ts()).parse_expression() else {
            self.err(codes::CONTRACT, span, format!("cannot parse the `{word}` clause as an expression"))?;
            return None;
        };
        cx.conditional_depth += 1;
        let lowered = self.expr(cx, &expr);
        cx.conditional_depth -= 1;
        self.truthy(cx, lowered?)
    }

    fn loop_cond(&mut self, cx: &mut FnCx, e: &Expression) -> Option<Expr> {
        // A loop condition runs on every iteration, so nothing may be hoisted.
        cx.conditional_depth += 1;
        let c = self.expr(cx, e);
        let c = c.and_then(|c| self.truthy(cx, c));
        cx.conditional_depth -= 1;
        c
    }

    fn for_stmt(&mut self, cx: &mut FnCx, f: &ast::ForStatement, span: Span) -> Option<Block> {
        let mut out = vec![];
        match &f.init {
            None => {}
            Some(ast::ForStatementInit::VariableDeclaration(d)) => {
                for decl in &d.declarations {
                    if let ast::BindingPattern::BindingIdentifier(id) = &decl.id {
                        cx.scopes.last_mut().unwrap().pending.insert(id.name.as_str().to_string());
                    }
                }
                let mut b = self.var_decl(cx, d)?;
                out.append(&mut cx.pre);
                out.append(&mut b);
            }
            Some(init) => {
                let e = init.as_expression()?;
                let mut b = self.expr_stmt(cx, e)?;
                out.append(&mut cx.pre);
                out.append(&mut b);
            }
        }
        let inv = self.loop_invariants(cx, &f.body)?;
        let cond = match &f.test {
            Some(t) => self.loop_cond(cx, t)?,
            None => Expr::lit_bool(true, span),
        };
        cx.loop_depth += 1;
        let body = self.sub_block(cx, &f.body);
        let step = match &f.update {
            Some(u) => {
                cx.conditional_depth += 1;
                let s = self.expr_stmt(cx, u);
                cx.conditional_depth -= 1;
                s
            }
            None => Some(vec![]),
        };
        cx.loop_depth -= 1;
        out.push(Stmt { kind: StmtKind::While { cond, body: body?, step: step?, inv }, span });
        Some(out)
    }

    fn var_decl(&mut self, cx: &mut FnCx, d: &ast::VariableDeclaration) -> Option<Block> {
        let mutable = match d.kind {
            ast::VariableDeclarationKind::Const => false,
            ast::VariableDeclarationKind::Let => true,
            ast::VariableDeclarationKind::Var => {
                self.unsupported(d.span, "`var`")?;
                return None;
            }
            _ => {
                self.unsupported(d.span, "this declaration kind")?;
                return None;
            }
        };
        let mut out = vec![];
        for decl in &d.declarations {
            let ast::BindingPattern::BindingIdentifier(id) = &decl.id else {
                self.unsupported(decl.span, "destructuring")?;
                return None;
            };
            let Some(init) = &decl.init else {
                self.err(codes::UNINITIALIZED, decl.span, format!("`{}` needs an initial value", id.name.as_str()))?;
                return None;
            };
            let value = self.expr(cx, init)?;
            out.append(&mut cx.pre);
            let declared = match &decl.type_annotation {
                Some(a) => Some(self.parse_type(&a.type_annotation, false)?),
                None => None,
            };
            let ty = match (declared, value.1) {
                (Some(t), _) => t,
                (None, TsTy::Undefined) => {
                    self.err(codes::TYPE, decl.span, "a variable initialized with `undefined` needs a type annotation")?;
                    return None;
                }
                (None, t) => t,
            };
            let init = self.coerce(cx, value, ty, sp(decl.span))?;
            let name = id.name.as_str();
            let scope = cx.scopes.last_mut().unwrap();
            scope.pending.remove(name);
            let var = new_local(cx, name, ty, mutable, sp(id.span));
            out.push(Stmt { kind: StmtKind::Let { var, init }, span: sp(decl.span) });
        }
        Some(out)
    }

    fn expr_stmt(&mut self, cx: &mut FnCx, e: &Expression) -> Option<Block> {
        let span = sp(e.span());
        match e {
            Expression::AssignmentExpression(a) => {
                let ast::AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left else {
                    self.unsupported(a.span, "assigning to anything but a local variable")?;
                    return None;
                };
                let b = self.lookup(cx, id.name.as_str(), id.span)?;
                if !b.mutable {
                    self.err(codes::CONST_ASSIGN, a.span, format!("cannot assign to `{}` because it is a constant", id.name.as_str()))?;
                }
                let rhs = self.expr(cx, &a.right)?;
                use ast::AssignmentOperator as A;
                let value = if a.operator == A::Assign {
                    rhs
                } else {
                    let op = match a.operator {
                        A::Addition => ast::BinaryOperator::Addition,
                        A::Subtraction => ast::BinaryOperator::Subtraction,
                        A::Multiplication => ast::BinaryOperator::Multiplication,
                        A::Division => ast::BinaryOperator::Division,
                        A::Remainder => ast::BinaryOperator::Remainder,
                        A::ShiftLeft => ast::BinaryOperator::ShiftLeft,
                        A::ShiftRight => ast::BinaryOperator::ShiftRight,
                        A::ShiftRightZeroFill => ast::BinaryOperator::ShiftRightZeroFill,
                        A::BitwiseOR => ast::BinaryOperator::BitwiseOR,
                        A::BitwiseXOR => ast::BinaryOperator::BitwiseXOR,
                        A::BitwiseAnd => ast::BinaryOperator::BitwiseAnd,
                        _ => {
                            self.unsupported(a.span, "this assignment operator")?;
                            return None;
                        }
                    };
                    let cur = (Expr::var(b.var, b.ty.core(), sp(id.span)), b.ty);
                    self.binary(cx, op, cur, rhs, a.span)?
                };
                let value = self.coerce(cx, value, b.ty, span)?;
                Some(vec![Stmt { kind: StmtKind::Assign { var: b.var, value }, span }])
            }
            Expression::UpdateExpression(u) => {
                let ast::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument else {
                    self.unsupported(u.span, "updating anything but a local variable")?;
                    return None;
                };
                let b = self.lookup(cx, id.name.as_str(), id.span)?;
                if !b.mutable {
                    self.err(codes::CONST_ASSIGN, u.span, format!("cannot assign to `{}` because it is a constant", id.name.as_str()))?;
                }
                if b.ty != TsTy::Number {
                    self.err(codes::TYPE, u.span, format!("`++`/`--` needs a number, but `{}` is {}", id.name.as_str(), b.ty.describe()))?;
                }
                let op = if u.operator == ast::UpdateOperator::Increment { BinOp::Add } else { BinOp::Sub };
                let value = Expr::binary(op, Expr::var(b.var, Ty::F64, span), Expr::lit_f64(1.0, span), Ty::F64, span);
                Some(vec![Stmt { kind: StmtKind::Assign { var: b.var, value }, span }])
            }
            Expression::SequenceExpression(s) => {
                let mut out = vec![];
                for e in &s.expressions {
                    let mut b = self.expr_stmt(cx, e)?;
                    out.append(&mut cx.pre);
                    out.append(&mut b);
                }
                Some(out)
            }
            Expression::ParenthesizedExpression(p) => self.expr_stmt(cx, &p.expression),
            other => {
                let (e, _) = self.expr(cx, other)?;
                Some(vec![Stmt { kind: StmtKind::Expr(e), span }])
            }
        }
    }

    // ---- names --------------------------------------------------------------

    fn lookup(&mut self, cx: &FnCx, name: &str, span: oxc_span::Span) -> Option<Binding> {
        for scope in cx.scopes.iter().rev() {
            if scope.poisoned.contains(name) && !scope.names.contains_key(name) {
                return None;
            }
            if scope.pending.contains(name) {
                self.err(codes::TDZ, span, format!("`{name}` is used before its declaration"))?;
            }
            if let Some(b) = scope.names.get(name) {
                return Some(*b);
            }
        }
        if self.sigs.contains_key(name) || self.non_native.contains(name) {
            self.unsupported(span, "using a function as a value")?;
        }
        self.diags.push(
            Diagnostic::error(codes::UNKNOWN_NAME, sp(span), format!("cannot find `{name}` in this native function"))
                .with_note("native functions can only use their parameters, their own locals and other native functions"),
        );
        None
    }

    // ---- expressions ----------------------------------------------------------

    fn expr(&mut self, cx: &mut FnCx, e: &Expression) -> Option<TExpr> {
        let span = sp(e.span());
        match e {
            Expression::NumericLiteral(n) => Some((Expr::lit_f64(n.value, span), TsTy::Number)),
            Expression::BooleanLiteral(b) => Some((Expr::lit_bool(b.value, span), TsTy::Boolean)),
            Expression::ParenthesizedExpression(p) => self.expr(cx, &p.expression),
            // Type assertions supply no evidence: keep the run-time type.
            Expression::TSAsExpression(a) => self.expr(cx, &a.expression),
            Expression::TSSatisfiesExpression(a) => self.expr(cx, &a.expression),
            Expression::TSNonNullExpression(a) => self.expr(cx, &a.expression),
            Expression::TSTypeAssertion(a) => self.expr(cx, &a.expression),
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                let shadowed = cx.scopes.iter().any(|s| s.names.contains_key(name) || s.pending.contains(name));
                if !shadowed {
                    if let (Some(t), "result") = (cx.result_ty, name) {
                        let r = Expr::new(ExprKind::Result, t.core(), span);
                        return Some(if cx.narrowed.contains(&Narrow::Result) { narrowed(r, t, span) } else { (r, t) });
                    }
                    match name {
                        "undefined" => return Some((Expr::new(ExprKind::Lit(Lit::Unit), Ty::Unit, span), TsTy::Undefined)),
                        "NaN" => return Some((Expr::lit_f64(f64::NAN, span), TsTy::Number)),
                        "Infinity" => return Some((Expr::lit_f64(f64::INFINITY, span), TsTy::Number)),
                        _ => {}
                    }
                }
                let b = self.lookup(cx, name, id.span)?;
                let v = Expr::var(b.var, b.ty.core(), span);
                Some(if cx.narrowed.contains(&Narrow::Var(b.var)) { narrowed(v, b.ty, span) } else { (v, b.ty) })
            }
            Expression::UnaryExpression(u) => {
                use ast::UnaryOperator as U;
                let a = self.expr(cx, &u.argument)?;
                match u.operator {
                    U::UnaryNegation => {
                        let n = self.number(cx, a, u.span)?;
                        Some((Expr::new(ExprKind::Unary(UnOp::Neg, Box::new(n)), Ty::F64, span), TsTy::Number))
                    }
                    U::UnaryPlus => Some((self.number(cx, a, u.span)?, TsTy::Number)),
                    U::LogicalNot => {
                        let b = self.truthy(cx, a)?;
                        Some((Expr::new(ExprKind::Unary(UnOp::Not, Box::new(b)), Ty::Bool, span), TsTy::Boolean))
                    }
                    U::BitwiseNot => {
                        let n = self.number(cx, a, u.span)?;
                        let i = Expr::intrinsic(Intrinsic::JsToInt32, vec![n], Ty::Int(IntTy::I32), span);
                        let r = Expr::new(ExprKind::Unary(UnOp::BitNot, Box::new(i)), Ty::Int(IntTy::I32), span);
                        Some((Expr::cast(r, Ty::F64, span), TsTy::Number))
                    }
                    _ => {
                        self.unsupported(u.span, &format!("the `{}` operator", u.operator.as_str()))?;
                        None
                    }
                }
            }
            Expression::BinaryExpression(b) => {
                let l = self.expr(cx, &b.left)?;
                let r = self.expr(cx, &b.right)?;
                self.binary(cx, b.operator, l, r, b.span)
            }
            Expression::LogicalExpression(l) => self.logical(cx, l),
            Expression::ConditionalExpression(c) => {
                let test = self.expr(cx, &c.test)?;
                let test = self.truthy(cx, test)?;
                let (yes, no) = (self.narrowings(cx, &c.test, true), self.narrowings(cx, &c.test, false));
                let mark = cx.narrowed.len();
                cx.conditional_depth += 1;
                cx.narrowed.extend(yes);
                let a = self.expr(cx, &c.consequent);
                cx.narrowed.truncate(mark);
                cx.narrowed.extend(no);
                let b = self.expr(cx, &c.alternate);
                cx.narrowed.truncate(mark);
                cx.conditional_depth -= 1;
                let (a, b) = (a?, b?);
                let ty = match (a.1, b.1) {
                    (x, y) if x == y => x,
                    (TsTy::Number | TsTy::NumberOrUndefined | TsTy::Undefined | TsTy::ByteOrUndefined, _)
                        if matches!(b.1, TsTy::Number | TsTy::NumberOrUndefined | TsTy::Undefined | TsTy::ByteOrUndefined) =>
                    {
                        TsTy::NumberOrUndefined
                    }
                    _ => {
                        self.err(codes::TYPE, c.span, format!("the branches have different types: {} and {}", a.1.describe(), b.1.describe()))?;
                        return None;
                    }
                };
                let a = self.coerce(cx, a, ty, span)?;
                let b = self.coerce(cx, b, ty, span)?;
                Some((Expr::new(ExprKind::Cond(Box::new(test), Box::new(a), Box::new(b)), ty.core(), span), ty))
            }
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str();
                if let Expression::Identifier(obj) = &m.object {
                    let shadowed = cx.scopes.iter().any(|s| s.names.contains_key(obj.name.as_str()));
                    if !shadowed {
                        if let Some(v) = global_constant(obj.name.as_str(), prop) {
                            return Some((Expr::lit_f64(v, span), TsTy::Number));
                        }
                    }
                }
                if m.optional {
                    self.unsupported(m.span, "optional chaining")?;
                }
                let obj = self.expr(cx, &m.object)?;
                match (obj.1, prop) {
                    (TsTy::Bytes, "length") => {
                        let len = Expr::new(ExprKind::Len(Box::new(obj.0)), Ty::Int(IntTy::Usize), span);
                        Some((Expr::cast(len, Ty::F64, span), TsTy::Number))
                    }
                    _ => {
                        self.unsupported(m.span, &format!("the property `{prop}` on {}", obj.1.describe()))?;
                        None
                    }
                }
            }
            Expression::ComputedMemberExpression(m) => {
                if m.optional {
                    self.unsupported(m.span, "optional chaining")?;
                }
                let obj = self.expr(cx, &m.object)?;
                if obj.1 != TsTy::Bytes {
                    self.unsupported(m.span, &format!("indexing into {}", obj.1.describe()))?;
                }
                let idx = self.expr(cx, &m.expression)?;
                let idx = self.number(cx, idx, m.expression.span())?;
                let e = Expr::intrinsic(Intrinsic::JsIndex, vec![obj.0, idx], TsTy::ByteOrUndefined.core(), span);
                Some((e, TsTy::ByteOrUndefined))
            }
            Expression::CallExpression(c) => self.call(cx, c),
            Expression::AssignmentExpression(a) => {
                self.unsupported(a.span, "an assignment used as a value")?;
                None
            }
            Expression::UpdateExpression(u) => {
                self.unsupported(u.span, "`++`/`--` used as a value")?;
                None
            }
            Expression::StringLiteral(s) => {
                self.unsupported(s.span, "a string")?;
                None
            }
            Expression::TemplateLiteral(s) => {
                self.unsupported(s.span, "a template string")?;
                None
            }
            Expression::NullLiteral(s) => {
                self.unsupported(s.span, "`null`")?;
                None
            }
            Expression::BigIntLiteral(s) => {
                self.unsupported(s.span, "a BigInt")?;
                None
            }
            Expression::ArrowFunctionExpression(s) => {
                self.unsupported(s.span, "a closure")?;
                None
            }
            Expression::FunctionExpression(s) => {
                self.unsupported(s.span, "a closure")?;
                None
            }
            Expression::ObjectExpression(s) => {
                self.unsupported(s.span, "an object literal")?;
                None
            }
            Expression::ArrayExpression(s) => {
                self.unsupported(s.span, "an array literal")?;
                None
            }
            Expression::NewExpression(s) => {
                self.unsupported(s.span, "`new`")?;
                None
            }
            other => {
                self.unsupported(other.span(), "this expression")?;
                None
            }
        }
    }

    fn logical(&mut self, cx: &mut FnCx, l: &ast::LogicalExpression) -> Option<TExpr> {
        let span = sp(l.span);
        let a = self.expr(cx, &l.left)?;
        // `x !== undefined && ..x..` and `x === undefined || ..x..`.
        let n = match l.operator {
            ast::LogicalOperator::And => self.narrowings(cx, &l.left, true),
            ast::LogicalOperator::Or => self.narrowings(cx, &l.left, false),
            _ => vec![],
        };
        let mark = cx.narrowed.len();
        cx.narrowed.extend(n);
        cx.conditional_depth += 1;
        let b = self.expr(cx, &l.right);
        cx.conditional_depth -= 1;
        cx.narrowed.truncate(mark);
        let b = b?;
        match l.operator {
            ast::LogicalOperator::And | ast::LogicalOperator::Or => {
                if a.1 != TsTy::Boolean || b.1 != TsTy::Boolean {
                    self.diags.push(
                        Diagnostic::error(
                            codes::TYPE,
                            sp(l.span),
                            format!("`{}` on {} and {} returns one of its operands, not a boolean", l.operator.as_str(), a.1.describe(), b.1.describe()),
                        )
                        .with_help("compare explicitly, for example `x !== 0`"),
                    );
                    return None;
                }
                let op = if l.operator == ast::LogicalOperator::And { BinOp::And } else { BinOp::Or };
                Some((Expr::binary(op, a.0, b.0, Ty::Bool, span), TsTy::Boolean))
            }
            ast::LogicalOperator::Coalesce => {
                // a ?? b: `b` only runs when `a` is undefined.
                let default = self.number(cx, b, l.right.span())?;
                match a.1 {
                    TsTy::Number => Some((a.0, TsTy::Number)),
                    TsTy::ByteOrUndefined | TsTy::NumberOrUndefined => {
                        let (t, tv) = self.temp(cx, a.0, a.1, span);
                        let is_some = Expr::intrinsic(Intrinsic::IsSome, vec![tv.clone()], Ty::Bool, span);
                        let some = match a.1 {
                            TsTy::ByteOrUndefined => Expr::intrinsic(Intrinsic::JsToNumber, vec![tv], Ty::F64, span),
                            _ => Expr::intrinsic(Intrinsic::Unwrap, vec![tv], Ty::F64, span),
                        };
                        let cond = Expr::new(ExprKind::Cond(Box::new(is_some), Box::new(some), Box::new(default)), Ty::F64, span);
                        Some((let_in(t, cond, span), TsTy::Number))
                    }
                    _ => {
                        self.unsupported(l.span, &format!("`??` on {}", a.1.describe()))?;
                        None
                    }
                }
            }
        }
    }

    /// Bind a value to a fresh local. Returns the binding and a reference.
    fn temp(&mut self, cx: &mut FnCx, e: Expr, t: TsTy, span: Span) -> ((VarId, Expr), Expr) {
        let v = new_hidden_local(cx, t.core(), span);
        let r = Expr::var(v, t.core(), span);
        ((v, e), r)
    }

    fn binary(&mut self, cx: &mut FnCx, op: ast::BinaryOperator, l: TExpr, r: TExpr, span_o: oxc_span::Span) -> Option<TExpr> {
        use ast::BinaryOperator as B;
        let span = sp(span_o);
        let arith = |op: BinOp, a: Expr, b: Expr| (Expr::binary(op, a, b, Ty::F64, span), TsTy::Number);
        let cmp = |op: BinOp, a: Expr, b: Expr| (Expr::binary(op, a, b, Ty::Bool, span), TsTy::Boolean);
        match op {
            B::Addition | B::Subtraction | B::Multiplication | B::Division | B::Remainder => {
                let a = self.number(cx, l, span_o)?;
                let b = self.number(cx, r, span_o)?;
                let op = match op {
                    B::Addition => BinOp::Add,
                    B::Subtraction => BinOp::Sub,
                    B::Multiplication => BinOp::Mul,
                    B::Division => BinOp::Div,
                    _ => BinOp::Rem,
                };
                Some(arith(op, a, b))
            }
            B::LessThan | B::LessEqualThan | B::GreaterThan | B::GreaterEqualThan => {
                let a = self.number(cx, l, span_o)?;
                let b = self.number(cx, r, span_o)?;
                let op = match op {
                    B::LessThan => BinOp::Lt,
                    B::LessEqualThan => BinOp::Le,
                    B::GreaterThan => BinOp::Gt,
                    _ => BinOp::Ge,
                };
                Some(cmp(op, a, b))
            }
            B::StrictEquality | B::StrictInequality => {
                let eq = self.strict_equals(cx, l, r, span)?;
                if op == B::StrictInequality {
                    Some((Expr::new(ExprKind::Unary(UnOp::Not, Box::new(eq)), Ty::Bool, span), TsTy::Boolean))
                } else {
                    Some((eq, TsTy::Boolean))
                }
            }
            B::Equality | B::Inequality => {
                self.diags.push(
                    Diagnostic::error(codes::LOOSE_EQUALITY, span, "loose equality (`==`, `!=`) is not supported in native functions")
                        .with_help("use `===` or `!==`"),
                );
                None
            }
            B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR => {
                let a = self.number(cx, l, span_o)?;
                let b = self.number(cx, r, span_o)?;
                let i32t = Ty::Int(IntTy::I32);
                let a = Expr::intrinsic(Intrinsic::JsToInt32, vec![a], i32t.clone(), span);
                let b = Expr::intrinsic(Intrinsic::JsToInt32, vec![b], i32t.clone(), span);
                let op = match op {
                    B::BitwiseAnd => BinOp::BitAnd,
                    B::BitwiseOR => BinOp::BitOr,
                    _ => BinOp::BitXor,
                };
                Some((Expr::cast(Expr::binary(op, a, b, i32t, span), Ty::F64, span), TsTy::Number))
            }
            B::ShiftLeft | B::ShiftRight | B::ShiftRightZeroFill => {
                let a = self.number(cx, l, span_o)?;
                let b = self.number(cx, r, span_o)?;
                let (conv, t) = if op == B::ShiftRightZeroFill {
                    (Intrinsic::JsToUint32, Ty::Int(IntTy::U32))
                } else {
                    (Intrinsic::JsToInt32, Ty::Int(IntTy::I32))
                };
                let a = Expr::intrinsic(conv, vec![a], t.clone(), span);
                let b = Expr::intrinsic(Intrinsic::JsToUint32, vec![b], Ty::Int(IntTy::U32), span);
                let k = if op == B::ShiftLeft { Intrinsic::WrappingShl } else { Intrinsic::WrappingShr };
                Some((Expr::cast(Expr::intrinsic(k, vec![a, b], t, span), Ty::F64, span), TsTy::Number))
            }
            B::Exponential => {
                self.unsupported(span_o, "the `**` operator")?;
                None
            }
            _ => {
                self.unsupported(span_o, &format!("the `{}` operator", op.as_str()))?;
                None
            }
        }
    }

    fn strict_equals(&mut self, cx: &mut FnCx, l: TExpr, r: TExpr, span: Span) -> Option<Expr> {
        use TsTy::*;
        let maybe = |t: TsTy| matches!(t, ByteOrUndefined | NumberOrUndefined);
        match (l.1, r.1) {
            (Number, Number) => Some(Expr::binary(BinOp::Eq, l.0, r.0, Ty::Bool, span)),
            (Boolean, Boolean) => Some(Expr::binary(BinOp::Eq, l.0, r.0, Ty::Bool, span)),
            (Undefined, Undefined) => Some(Expr::lit_bool(true, span)),
            (a, Undefined) if maybe(a) => {
                let s = Expr::intrinsic(Intrinsic::IsSome, vec![l.0], Ty::Bool, span);
                Some(Expr::new(ExprKind::Unary(UnOp::Not, Box::new(s)), Ty::Bool, span))
            }
            (Undefined, b) if maybe(b) => self.strict_equals(cx, r, l, span),
            (Number | Boolean, Undefined) => Some(discard(l.0, Expr::lit_bool(false, span), cx, span)),
            (Undefined, Number | Boolean) => Some(discard(r.0, Expr::lit_bool(false, span), cx, span)),
            // undefined coerces to NaN, and NaN equals nothing, so one
            // possibly-undefined side compares correctly as a number.
            (a, Number) if maybe(a) => {
                let a = self.number(cx, l, oxc_span::Span::new(span.lo, span.hi))?;
                Some(Expr::binary(BinOp::Eq, a, r.0, Ty::Bool, span))
            }
            (Number, b) if maybe(b) => self.strict_equals(cx, r, l, span),
            (a, b) if maybe(a) && maybe(b) => {
                // Both may be undefined: undefined === undefined is true.
                let (ta, va) = self.temp(cx, l.0, a, span);
                let (tb, vb) = self.temp(cx, r.0, b, span);
                let any = Expr::binary(
                    BinOp::Or,
                    Expr::intrinsic(Intrinsic::IsSome, vec![va.clone()], Ty::Bool, span),
                    Expr::intrinsic(Intrinsic::IsSome, vec![vb.clone()], Ty::Bool, span),
                    Ty::Bool,
                    span,
                );
                let na = self.number(cx, (va, a), oxc_span::Span::new(span.lo, span.hi))?;
                let nb = self.number(cx, (vb, b), oxc_span::Span::new(span.lo, span.hi))?;
                let eq = Expr::binary(BinOp::Eq, na, nb, Ty::Bool, span);
                let c = Expr::new(ExprKind::Cond(Box::new(any), Box::new(eq), Box::new(Expr::lit_bool(true, span))), Ty::Bool, span);
                Some(let_in(ta, let_in(tb, c, span), span))
            }
            (a, b) => {
                self.diags.push(Diagnostic::error(
                    codes::TYPE,
                    span,
                    format!("comparing {} with {} with `===`", a.describe(), b.describe()),
                ));
                None
            }
        }
    }

    fn call(&mut self, cx: &mut FnCx, c: &ast::CallExpression) -> Option<TExpr> {
        let span = sp(c.span);
        if c.optional {
            self.unsupported(c.span, "optional calls")?;
        }
        let mut args = vec![];
        for a in &c.arguments {
            match a.as_expression() {
                Some(e) => args.push((e, self.expr(cx, e)?)),
                None => {
                    self.unsupported(a.span(), "a spread argument")?;
                    return None;
                }
            }
        }
        match &c.callee {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                let Some(sig) = self.sigs.get(name).cloned() else {
                    if self.non_native.contains(name) {
                        self.diags.push(
                            Diagnostic::error(codes::CALLS_NON_NATIVE, sp(c.span), format!("`{name}` is not a native function"))
                                .with_help(format!("add \"use native\" to the start of `{name}`'s body")),
                        );
                    } else {
                        self.diags.push(Diagnostic::error(codes::UNKNOWN_NAME, sp(id.span), format!("cannot find function `{name}`")));
                    }
                    return None;
                };
                if sig.params.len() != args.len() {
                    self.err(codes::ARITY, c.span, format!("`{name}` takes {} arguments but {} were given", sig.params.len(), args.len()))?;
                }
                let mut vals = vec![];
                for ((_, a), p) in args.into_iter().zip(&sig.params) {
                    vals.push(self.coerce(cx, a, *p, span)?);
                }
                Some((Expr::new(ExprKind::Call(sig.id, vals), sig.ret.core(), span), sig.ret))
            }
            Expression::StaticMemberExpression(m) => {
                let method = m.property.name.as_str();
                if let Expression::Identifier(obj) = &m.object {
                    if obj.name.as_str() == "Math" && !cx.scopes.iter().any(|s| s.names.contains_key("Math")) {
                        return self.math(cx, method, args, c.span);
                    }
                }
                let recv = self.expr(cx, &m.object)?;
                match (recv.1, method) {
                    (TsTy::Bytes, "subarray") | (TsTy::Bytes, "slice") => {
                        if args.len() > 2 {
                            self.err(codes::ARITY, c.span, format!("`{method}` takes at most 2 arguments"))?;
                        }
                        let mut it = args.into_iter();
                        let begin = match it.next() {
                            Some((e, a)) => self.number(cx, a, e.span())?,
                            None => Expr::lit_f64(0.0, span),
                        };
                        let end = match it.next() {
                            Some((e, a)) => self.number(cx, a, e.span())?,
                            None => Expr::lit_f64(f64::INFINITY, span),
                        };
                        let view = Expr::intrinsic(Intrinsic::JsSubarray, vec![recv.0, begin, end], TsTy::Bytes.core(), span);
                        if method == "subarray" {
                            return Some((view, TsTy::Bytes));
                        }
                        // `slice` copies into a new buffer: an allocation.
                        if cx.conditional_depth > 0 {
                            self.unsupported(c.span, "`slice` inside a loop condition, `?:`, `&&`, `||` or `??`")?;
                        }
                        let vec_ty = Ty::Vec(Box::new(Ty::Int(IntTy::U8)));
                        let v = new_hidden_local(cx, vec_ty.clone(), span);
                        let copy = Expr::intrinsic(Intrinsic::SliceToVec, vec![view], vec_ty.clone(), span);
                        cx.pre.push(Stmt { kind: StmtKind::Let { var: v, init: copy }, span });
                        let as_slice = Expr::intrinsic(Intrinsic::VecAsSlice, vec![Expr::var(v, vec_ty, span)], TsTy::Bytes.core(), span);
                        Some((as_slice, TsTy::Bytes))
                    }
                    _ => {
                        self.unsupported(c.span, &format!("calling `{method}` on {}", recv.1.describe()))?;
                        None
                    }
                }
            }
            other => {
                self.unsupported(other.span(), "this kind of call")?;
                None
            }
        }
    }

    fn math(&mut self, cx: &mut FnCx, method: &str, args: Vec<(&Expression, TExpr)>, span_o: oxc_span::Span) -> Option<TExpr> {
        let span = sp(span_o);
        let (k, arity) = match method {
            "floor" => (Intrinsic::F64Floor, 1),
            "trunc" => (Intrinsic::F64Trunc, 1),
            "abs" => (Intrinsic::F64Abs, 1),
            "min" => (Intrinsic::F64Min, 2),
            "max" => (Intrinsic::F64Max, 2),
            _ => {
                self.unsupported(span_o, &format!("`Math.{method}`"))?;
                return None;
            }
        };
        if args.len() != arity {
            self.unsupported(span_o, &format!("`Math.{method}` with {} arguments", args.len()))?;
        }
        let mut vals = vec![];
        for (e, a) in args {
            vals.push(self.number(cx, a, e.span())?);
        }
        Some((Expr::intrinsic(k, vals, Ty::F64, span), TsTy::Number))
    }

    // ---- conversions -----------------------------------------------------------

    /// ToNumber for the operand of an arithmetic or relational operator.
    fn number(&mut self, _cx: &mut FnCx, (e, t): TExpr, span: oxc_span::Span) -> Option<Expr> {
        match t {
            TsTy::Number => Some(e),
            TsTy::ByteOrUndefined => {
                let s = e.span;
                Some(Expr::intrinsic(Intrinsic::JsToNumber, vec![e], Ty::F64, s))
            }
            other => {
                self.diags.push(
                    Diagnostic::error(codes::TYPE, sp(span), format!("expected a number, found {}", other.describe()))
                        .with_note("TypeScript rejects arithmetic on this type, and the native subset does too"),
                );
                None
            }
        }
    }

    /// JavaScript truthiness, for conditions.
    fn truthy(&mut self, cx: &mut FnCx, (e, t): TExpr) -> Option<Expr> {
        let span = e.span;
        match t {
            TsTy::Boolean => Some(e),
            TsTy::Number => {
                // x is truthy iff x is not 0, -0 or NaN.
                let (tmp, v) = self.temp(cx, e, t, span);
                let nz = Expr::binary(BinOp::Ne, v.clone(), Expr::lit_f64(0.0, span), Ty::Bool, span);
                let not_nan = Expr::binary(BinOp::Eq, v.clone(), v, Ty::Bool, span);
                Some(let_in(tmp, Expr::binary(BinOp::And, nz, not_nan, Ty::Bool, span), span))
            }
            TsTy::ByteOrUndefined => {
                let (tmp, v) = self.temp(cx, e, t, span);
                let is_some = Expr::intrinsic(Intrinsic::IsSome, vec![v.clone()], Ty::Bool, span);
                let n = Expr::intrinsic(Intrinsic::JsToNumber, vec![v], Ty::F64, span);
                let nz = Expr::binary(BinOp::Ne, n, Expr::lit_f64(0.0, span), Ty::Bool, span);
                Some(let_in(tmp, Expr::binary(BinOp::And, is_some, nz, Ty::Bool, span), span))
            }
            TsTy::NumberOrUndefined => {
                let (tmp, v) = self.temp(cx, e, t, span);
                let is_some = Expr::intrinsic(Intrinsic::IsSome, vec![v.clone()], Ty::Bool, span);
                let n = Expr::intrinsic(Intrinsic::UnwrapOr, vec![v, Expr::lit_f64(0.0, span)], Ty::F64, span);
                let inner = self.truthy(cx, (n, TsTy::Number))?;
                Some(let_in(tmp, Expr::binary(BinOp::And, is_some, inner, Ty::Bool, span), span))
            }
            TsTy::Bytes => Some(discard(e, Expr::lit_bool(true, span), cx, span)),
            TsTy::Undefined | TsTy::Void => Some(Expr::lit_bool(false, span)),
        }
    }

    /// Convert a value to the representation of `to`, as JavaScript would
    /// see it unchanged. Fails when the value may not have type `to`.
    fn coerce(&mut self, cx: &mut FnCx, (e, from): TExpr, to: TsTy, span: Span) -> Option<Expr> {
        if from == to {
            return Some(e);
        }
        match (from, to) {
            (TsTy::Number, TsTy::NumberOrUndefined) => Some(Expr::new(ExprKind::Some(Box::new(e)), to.core(), span)),
            (TsTy::Undefined, TsTy::NumberOrUndefined) => Some(Expr::new(ExprKind::None, to.core(), span)),
            (TsTy::ByteOrUndefined, TsTy::NumberOrUndefined) => {
                let (tmp, v) = self.temp(cx, e, from, span);
                let is_some = Expr::intrinsic(Intrinsic::IsSome, vec![v.clone()], Ty::Bool, span);
                let n = Expr::intrinsic(Intrinsic::JsToNumber, vec![v], Ty::F64, span);
                let some = Expr::new(ExprKind::Some(Box::new(n)), to.core(), span);
                let none = Expr::new(ExprKind::None, to.core(), span);
                Some(let_in(tmp, Expr::new(ExprKind::Cond(Box::new(is_some), Box::new(some), Box::new(none)), to.core(), span), span))
            }
            (TsTy::ByteOrUndefined, TsTy::Number) => {
                self.diags.push(
                    Diagnostic::error(codes::MAYBE_UNDEFINED, span, "this element read can be `undefined`, but a `number` is required here")
                        .with_note("TypeScript types `bytes[i]` as `number`, but an out-of-range read yields `undefined` at run time")
                        .with_help("check the index against `.length` first, or supply a default with `?? 0`"),
                );
                None
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    codes::TYPE,
                    span,
                    format!("expected {}, found {}", to.describe(), from.describe()),
                ));
                None
            }
        }
    }
}

fn global_constant(obj: &str, prop: &str) -> Option<f64> {
    match (obj, prop) {
        ("Number", "MAX_SAFE_INTEGER") => Some(9007199254740991.0),
        ("Number", "MIN_SAFE_INTEGER") => Some(-9007199254740991.0),
        ("Number", "EPSILON") => Some(f64::EPSILON),
        ("Number", "MAX_VALUE") => Some(f64::MAX),
        ("Number", "MIN_VALUE") => Some(5e-324),
        ("Number", "POSITIVE_INFINITY") => Some(f64::INFINITY),
        ("Number", "NEGATIVE_INFINITY") => Some(f64::NEG_INFINITY),
        ("Number", "NaN") => Some(f64::NAN),
        _ => None,
    }
}

/// In `ensures`, a parameter means its value on entry.
fn old_params(e: &mut Expr, params: &[VarId]) {
    if let ExprKind::Var(v) = e.kind {
        if params.contains(&v) {
            e.kind = ExprKind::Old(v);
        }
        return;
    }
    match &mut e.kind {
        ExprKind::Unary(_, a) | ExprKind::Len(a) | ExprKind::Cast(a) | ExprKind::Some(a) | ExprKind::Field(a, _) => {
            old_params(a, params)
        }
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) | ExprKind::Get(a, b) | ExprKind::Let(_, a, b) => {
            old_params(a, params);
            old_params(b, params);
        }
        ExprKind::Cond(a, b, c) => {
            old_params(a, params);
            old_params(b, params);
            old_params(c, params);
        }
        ExprKind::Call(_, args) | ExprKind::Intrinsic(_, args) | ExprKind::StructLit(_, args) => {
            for a in args {
                old_params(a, params);
            }
        }
        _ => {}
    }
}

fn new_local(cx: &mut FnCx, name: &str, t: TsTy, mutable: bool, span: Span) -> VarId {
    let v = cx.locals.len() as VarId;
    cx.locals.push(Local { name: name.to_string(), ty: t.core(), mutable, span });
    cx.scopes.last_mut().unwrap().names.insert(name.to_string(), Binding { var: v, ty: t, mutable });
    v
}

/// A narrowed `number | undefined` read as a `number`. The test that
/// narrowed it guarantees the value is present.
fn narrowed(e: Expr, t: TsTy, span: Span) -> TExpr {
    match t {
        TsTy::NumberOrUndefined => (Expr::intrinsic(Intrinsic::Unwrap, vec![e], Ty::F64, span), TsTy::Number),
        TsTy::ByteOrUndefined => (Expr::intrinsic(Intrinsic::JsToNumber, vec![e], Ty::F64, span), TsTy::Number),
        _ => (e, t),
    }
}

/// The clause of an `"invariant <expr>"` directive and its offset in the file.
fn invariant_text<'a>(e: &'a Expression) -> Option<(&'a str, u32)> {
    let Expression::StringLiteral(l) = e else { return None };
    let raw = l.raw.as_ref()?.as_str();
    let inner = &raw[1..raw.len().saturating_sub(1)];
    let rest = inner.strip_prefix("invariant ")?;
    Some((rest, l.span.start + 1 + "invariant ".len() as u32))
}

/// A statement after which control never continues to the next one.
fn always_exits(s: &Statement) -> bool {
    match s {
        Statement::ReturnStatement(_) | Statement::BreakStatement(_) | Statement::ContinueStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(b) => b.body.last().is_some_and(always_exits),
        Statement::IfStatement(i) => always_exits(&i.consequent) && i.alternate.as_ref().is_some_and(always_exits),
        _ => false,
    }
}

fn new_hidden_local(cx: &mut FnCx, ty: Ty, span: Span) -> VarId {
    let v = cx.locals.len() as VarId;
    cx.locals.push(Local { name: format!("$t{v}"), ty, mutable: false, span });
    v
}

fn let_in((v, init): (VarId, Expr), body: Expr, span: Span) -> Expr {
    let ty = body.ty.clone();
    Expr::new(ExprKind::Let(v, Box::new(init), Box::new(body)), ty, span)
}

/// Evaluate `e` for its effects, then yield `value`.
fn discard(e: Expr, value: Expr, cx: &mut FnCx, span: Span) -> Expr {
    if matches!(e.kind, ExprKind::Var(_) | ExprKind::Lit(_)) {
        return value;
    }
    let v = new_hidden_local(cx, e.ty.clone(), span);
    let_in((v, e), value, span)
}
