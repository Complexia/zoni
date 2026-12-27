//! Compatibility analysis (`zoni analyze`): every function-like declaration
//! in a file is checked as if it began with `"use native"`, without
//! changing the file, and each rejection is classified into a reason that
//! can be counted across a corpus.
//!
//! Candidates are top-level function declarations (exported or not,
//! including `export default`), arrow functions and function expressions
//! bound to a top-level `const`, and class methods, getters and setters.
//! Constructors are counted but not analyzed: they initialize `this`, which
//! the subset has no model of.
//!
//! The checker runs in analysis mode: after an error it keeps going (the
//! rest of a signature, the branches of an `if` whose test failed, the
//! parts of an unsupported statement), so a function's blockers are every
//! problem the checker can see, not only the first. Within one expression
//! the first problem still stops it, and the uses of a rejected binding are
//! not reported again. Whether a function is accepted does not change:
//! [`lower_selected`] lowers the accepted ones in the normal mode.

use std::collections::{BTreeSet, HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{self, Expression, Statement};
use oxc_span::GetSpan;
use zoni_core::ir::{Contract, FnId, Function, Module, Origin};
use zoni_core::{Diagnostic, SourceFile, Span, Ty};

use crate::{FnBody, FnLike, Lowered, Lowerer, clause_writes, codes, lower_functions, module_constants, module_early_errors, module_value_names, parse_file, sp};

/// A function-like declaration that `zoni analyze` treats as native.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// The Core name (`f`, `Class.method`), unique in the file.
    pub name: String,
    /// The name as written: `f`, `Class.method`, `Class.get size`.
    pub display: String,
    /// `function`, `arrow function`, `function expression`, `method`,
    /// `static method`, `getter` or `setter`.
    pub kind: &'static str,
    pub exported: bool,
    pub span: Span,
    /// Has a `requires` or `ensures` directive.
    pub has_contract: bool,
}

/// One reason a candidate is rejected.
#[derive(Clone, Debug)]
pub struct Blocker {
    pub code: &'static str,
    /// A short description of the construct, stable across files, used to
    /// rank blockers (`a string literal`, `the type \`string\``).
    pub reason: String,
    /// The specific instance (a name, a type), or empty.
    pub detail: String,
    pub message: String,
    pub span: Span,
}

pub struct FnAnalysis {
    pub candidate: Candidate,
    /// The problems found in the function itself.
    pub blockers: Vec<Blocker>,
    /// Other candidates in the file that it calls.
    pub callees: BTreeSet<String>,
    /// Uses of rejected bindings (a parameter of an unsupported type, a
    /// local whose initializer failed) that were skipped rather than
    /// checked. When this is not zero, supporting the reported blockers may
    /// uncover more.
    pub hidden_uses: usize,
}

#[derive(Default)]
pub struct FileAnalysis {
    pub functions: Vec<FnAnalysis>,
    /// The first syntax error, if the file does not parse. Its functions
    /// are not counted.
    pub syntax_error: Option<Diagnostic>,
    /// Class constructors, which are not analyzed.
    pub constructors: usize,
}

/// Top-level names of a file that a native function cannot use, by kind.
#[derive(Default)]
struct ModuleNames {
    imports: HashSet<String>,
    /// Value bindings: `const`, `let`, `var`, `class`, `enum`, `namespace`, `declare`.
    values: HashMap<String, &'static str>,
    /// Type declarations: `interface`, `alias`, `enum`, `class`, `imported`.
    types: HashMap<String, &'static str>,
}

struct Cand<'a> {
    f: FnLike<'a>,
    info: Candidate,
    type_params: HashSet<String>,
    /// Bound to a `const` with a type annotation, which types it.
    contextual: bool,
}

fn type_param_names(d: Option<&ast::TSTypeParameterDeclaration>) -> impl Iterator<Item = String> {
    d.into_iter().flat_map(|d| d.params.iter().map(|p| p.name.name.as_str().to_string()))
}

/// A Core name for `display`: letters, digits, `_`, `$` and `.`.
fn core_name(display: &str) -> String {
    display.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.' { c } else { '_' }).collect()
}

fn has_contract(f: &FnLike) -> bool {
    f.directives().iter().any(|d| {
        let t = d.directive.as_str().trim_start();
        t.starts_with("requires ") || t.starts_with("ensures ")
    })
}

struct Collector<'a, 's> {
    file: &'s SourceFile,
    cands: Vec<Cand<'a>>,
    names: ModuleNames,
    used: HashSet<String>,
    constructors: usize,
    /// The index of the top-level statement being collected.
    order: usize,
}

impl<'a> Collector<'a, '_> {
    fn push(&mut self, f: FnLike<'a>, display: String, kind: &'static str, outer: &HashSet<String>) {
        self.push_typed(f, display, kind, outer, false)
    }

    fn push_typed(&mut self, f: FnLike<'a>, display: String, kind: &'static str, outer: &HashSet<String>, contextual: bool) {
        if f.body.is_none() {
            return;
        }
        let mut name = core_name(&display);
        if !self.used.insert(name.clone()) {
            let mut n = 2;
            while !self.used.insert(format!("{name}${n}")) {
                n += 1;
            }
            name = format!("{name}${n}");
        }
        let mut type_params = outer.clone();
        type_params.extend(type_param_names(f.type_parameters));
        let info = Candidate { name: name.clone(), display, kind, exported: f.exported, span: sp(f.span), has_contract: has_contract(&f) };
        // Only a function declaration is hoisted. A function expression or
        // arrow exists once its `const` is initialized, and a method once
        // its class is.
        let hoisted = kind == "function";
        self.cands.push(Cand { f: FnLike { name, order: self.order, hoisted, ..f }, info, type_params, contextual });
    }

    fn function(&mut self, f: &'a ast::Function<'a>, name: String, kind: &'static str, exported: bool, contextual: bool) {
        self.push_typed(FnLike::function(f, String::new(), exported), name, kind, &HashSet::new(), contextual);
    }

    fn arrow(&mut self, a: &'a ast::ArrowFunctionExpression<'a>, name: String, exported: bool, contextual: bool) {
        let body = match &a.body {
            ast::ArrowFunctionBody::FunctionBody(b) => FnBody::Block(b),
            other => match other.as_expression() {
                Some(e) => FnBody::Expr(e),
                None => return,
            },
        };
        let f = FnLike {
            name: String::new(),
            span: a.span,
            params: &a.params,
            return_type: a.return_type.as_deref(),
            type_parameters: a.type_parameters.as_deref(),
            body: Some(body),
            is_async: a.r#async,
            is_generator: false,
            exported,
            order: 0,
            hoisted: false,
            method: false,
            arrow: true,
        };
        self.push_typed(f, name, "arrow function", &HashSet::new(), contextual);
    }

    /// A function-valued initializer: `const f = (..) => ..` or `const f = function (..) {..}`.
    fn value(&mut self, e: &'a Expression<'a>, name: String, exported: bool, contextual: bool) -> bool {
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(a) => {
                self.arrow(a, name, exported, contextual);
                true
            }
            Expression::FunctionExpression(f) => {
                self.function(f, name, "function expression", exported, contextual);
                true
            }
            _ => false,
        }
    }

    fn class(&mut self, c: &'a ast::Class<'a>, fallback: &str, exported: bool) {
        let cname = c.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_else(|| fallback.to_string());
        self.names.values.insert(cname.clone(), "class");
        self.names.types.insert(cname.clone(), "class");
        let outer: HashSet<String> = type_param_names(c.type_parameters.as_deref()).collect();
        for el in &c.body.body {
            let ast::ClassElement::MethodDefinition(m) = el else { continue };
            let key = match &m.key {
                ast::PropertyKey::PrivateIdentifier(p) => format!("#{}", p.name.as_str()),
                ast::PropertyKey::StaticIdentifier(id) => id.name.as_str().to_string(),
                ast::PropertyKey::StaticStringLiteral(l) => self.file.snippet(sp(l.span)).trim_matches(['"', '\'']).to_string(),
                k => format!("[{}]", self.file.snippet(sp(k.span()))),
            };
            let (kind, display) = match m.kind {
                ast::MethodDefinitionKind::Constructor => {
                    if m.value.body.is_some() {
                        self.constructors += 1;
                    }
                    continue;
                }
                ast::MethodDefinitionKind::Get => ("getter", format!("{cname}.get {key}")),
                ast::MethodDefinitionKind::Set => ("setter", format!("{cname}.set {key}")),
                ast::MethodDefinitionKind::Method if m.r#static => ("static method", format!("{cname}.{key}")),
                ast::MethodDefinitionKind::Method => ("method", format!("{cname}.{key}")),
            };
            let f = FnLike { method: true, ..FnLike::function(&m.value, String::new(), exported) };
            self.push(f, display, kind, &outer);
        }
    }

    fn declaration(&mut self, d: &'a ast::Declaration<'a>, exported: bool) {
        match d {
            ast::Declaration::FunctionDeclaration(f) => {
                let name = f.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_default();
                if f.body.is_none() {
                    self.names.values.entry(name).or_insert("declare");
                } else {
                    self.function(f, name, "function", exported, false);
                }
            }
            ast::Declaration::VariableDeclaration(v) => {
                let kind = match v.kind {
                    ast::VariableDeclarationKind::Const => "const",
                    ast::VariableDeclarationKind::Let => "let",
                    ast::VariableDeclarationKind::Var => "var",
                    _ => "const",
                };
                for decl in &v.declarations {
                    if let (ast::BindingPattern::BindingIdentifier(id), Some(init), "const") = (&decl.id, &decl.init, kind) {
                        if self.value(init, id.name.as_str().to_string(), exported, decl.type_annotation.is_some()) {
                            continue;
                        }
                    }
                    let kind = if v.declare { "declare" } else { kind };
                    for id in decl.id.get_binding_identifiers() {
                        self.names.values.insert(id.name.as_str().to_string(), kind);
                    }
                }
            }
            ast::Declaration::ClassDeclaration(c) => self.class(c, "default", exported),
            ast::Declaration::TSTypeAliasDeclaration(t) => {
                self.names.types.insert(t.id.name.as_str().to_string(), "alias");
            }
            ast::Declaration::TSInterfaceDeclaration(t) => {
                self.names.types.insert(t.id.name.as_str().to_string(), "interface");
            }
            ast::Declaration::TSEnumDeclaration(t) => {
                self.names.types.insert(t.id.name.as_str().to_string(), "enum");
                self.names.values.insert(t.id.name.as_str().to_string(), "enum");
            }
            ast::Declaration::TSNamespaceDeclaration(n) => {
                self.names.values.insert(self.file.snippet(sp(n.id.span())).to_string(), "namespace");
            }
            _ => {}
        }
    }

    fn statement(&mut self, s: &'a Statement<'a>) {
        match s {
            Statement::ImportDeclaration(i) => {
                for spec in i.specifiers.iter().flatten() {
                    let n = spec.local().name.as_str().to_string();
                    self.names.imports.insert(n.clone());
                    self.names.types.entry(n).or_insert("imported");
                }
            }
            Statement::ExportDeclaration(e) => self.declaration(&e.declaration, true),
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    let name = f.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_else(|| "default".into());
                    self.function(f, name, "function", true, false);
                }
                ast::ExportDefaultDeclarationKind::ClassDeclaration(c) => self.class(c, "default", true),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.value(e, "default".into(), true, false);
                    }
                }
            },
            other => {
                if let Some(d) = other.as_declaration() {
                    self.declaration(d, false);
                }
            }
        }
    }
}

fn collect<'a, 's>(program: &'a ast::Program<'a>, file: &'s SourceFile) -> Collector<'a, 's> {
    let mut c = Collector { file, cands: vec![], names: ModuleNames::default(), used: HashSet::new(), constructors: 0, order: 0 };
    for (order, s) in program.body.iter().enumerate() {
        c.order = order;
        c.statement(s);
    }
    c
}

/// Check every candidate in `file` as if it had `"use native"`.
pub fn analyze_file(file: &SourceFile) -> FileAnalysis {
    let allocator = Allocator::default();
    let (ret, loading) = parse_file(&allocator, file);
    if let Some(d) = ret.diagnostics.first() {
        let span = d.labels.first().map(|l| Span::new(l.offset() as u32, (l.offset() + l.len()) as u32)).unwrap_or_default();
        let diag = Diagnostic::error(codes::PARSE, span, format!("TypeScript syntax error: {}", d.message));
        return FileAnalysis { syntax_error: Some(diag), ..Default::default() };
    }
    // An early error rejects the whole module, as a syntax error does.
    if let Some(diag) = module_early_errors(&ret, &loading).into_iter().next() {
        return FileAnalysis { syntax_error: Some(diag), ..Default::default() };
    }
    let c = collect(&ret.program, file);
    let mut lw = Lowerer::new(file, vec![]);
    lw.consts = module_constants(&ret.program);
    lw.module_names = module_value_names(&ret.program);
    lw.set_loading(&ret.program, &loading);
    lw.collect = true;
    lw.type_decls = c.names.types.clone();
    let mut ranges = vec![];
    for (i, cand) in c.cands.iter().enumerate() {
        lw.type_params = cand.type_params.clone();
        lw.contextual = cand.contextual;
        let start = lw.diags.len();
        if let Some(sig) = lw.signature(&cand.f, i as FnId) {
            lw.sigs.insert(cand.f.name.clone(), sig);
        }
        ranges.push(vec![start..lw.diags.len()]);
    }
    let fns: Vec<&FnLike> = c.cands.iter().map(|cand| &cand.f).collect();
    let inferred = lw.infer_returns(&fns, |lw, i| {
        lw.type_params = c.cands[i].type_params.clone();
        lw.contextual = c.cands[i].contextual;
    });
    let mut hidden = vec![];
    let mut module = Module { name: file.name.clone(), ..Default::default() };
    for (i, cand) in c.cands.iter().enumerate() {
        lw.type_params = cand.type_params.clone();
        let start = lw.diags.len();
        let before = lw.hidden;
        let lowered = lw.function(&cand.f);
        // One that did not translate has its own blockers, which its callers
        // inherit. An empty function keeps the others' numbers right.
        module.functions.push(lowered.unwrap_or_else(|| Function {
            name: cand.f.name.clone(),
            params: vec![],
            modes: vec![],
            ret: Ty::Unit,
            locals: vec![],
            body: vec![],
            contract: Contract::default(),
            origin: Origin::TypeScript,
            exported: false,
            span: cand.info.span,
        }));
        ranges[i].push(inferred[i].0.clone());
        ranges[i].push(start..lw.diags.len());
        hidden.push(lw.hidden - before + inferred[i].1);
    }
    for (i, d) in clause_writes(&module) {
        let at = lw.diags.len();
        lw.diags.push(d);
        lw.key("a contract clause that calls a function that writes", "");
        ranges[i].push(at..at + 1);
    }
    let mut functions = vec![];
    for ((cand, rs), hidden_uses) in c.cands.iter().zip(ranges).zip(hidden) {
        let mut blockers = vec![];
        for i in rs.into_iter().flatten() {
            let d = &lw.diags[i];
            if !d.is_error() {
                continue;
            }
            let (reason, detail) = classify(d, lw.keys.get(&i), file, &c.names);
            blockers.push(Blocker { code: d.code, reason, detail, message: d.message.clone(), span: d.span });
        }
        let callees = lw.calls.iter().filter(|(a, b)| *a == cand.f.name && *b != cand.f.name).map(|(_, b)| b.clone()).collect();
        functions.push(FnAnalysis { candidate: cand.info.clone(), blockers, callees, hidden_uses });
    }
    FileAnalysis { functions, syntax_error: None, constructors: c.constructors }
}

/// Lower the candidates named in `selected` as native functions, and treat
/// the others as functions without `"use native"`: the normal checker and
/// translation, on the functions `zoni analyze` found eligible.
pub fn lower_selected(file: &SourceFile, selected: &BTreeSet<String>) -> Lowered {
    let allocator = Allocator::default();
    let (ret, loading) = parse_file(&allocator, file);
    let module = Module { name: file.name.clone(), ..Default::default() };
    if !ret.diagnostics.is_empty() {
        let d = Diagnostic::error(codes::PARSE, Span::default(), "TypeScript syntax error");
        return Lowered { module, diagnostics: vec![d], skipped: vec![] };
    }
    let c = collect(&ret.program, file);
    let mut lw = Lowerer::new(file, vec![]);
    lw.consts = module_constants(&ret.program);
    lw.module_names = module_value_names(&ret.program);
    lw.set_loading(&ret.program, &loading);
    let mut native = vec![];
    let mut skipped = vec![];
    for cand in c.cands {
        if selected.contains(&cand.f.name) {
            native.push(cand.f);
        } else {
            lw.non_native.insert(cand.f.name.clone());
            skipped.push(cand.f.name);
        }
    }
    lower_functions(lw, module, &native, skipped)
}

// ---- classification ---------------------------------------------------------

/// Names every JavaScript environment (or Node, or a browser) provides.
const GLOBALS: &[&str] = &[
    "AbortController", "Array", "ArrayBuffer", "Atomics", "BigInt", "BigInt64Array", "BigUint64Array", "Blob", "Boolean", "Buffer", "Bun",
    "DataView", "Date", "Deno", "Error", "EvalError", "Event", "EventTarget", "File", "Float32Array", "Float64Array", "FormData", "Function",
    "Headers", "Int16Array", "Int32Array", "Int8Array", "Intl", "JSON", "Map", "Math", "Number", "Object", "Promise", "Proxy", "RangeError",
    "ReadableStream", "ReferenceError", "Reflect", "RegExp", "Request", "Response", "Set", "SharedArrayBuffer", "String", "Symbol",
    "SyntaxError", "TextDecoder", "TextEncoder", "TransformStream", "TypeError", "URIError", "URL", "URLSearchParams", "Uint16Array",
    "Uint32Array", "Uint8Array", "Uint8ClampedArray", "WeakMap", "WeakRef", "WeakSet", "WritableStream", "atob", "btoa", "clearInterval",
    "clearTimeout", "console", "crypto", "decodeURI", "decodeURIComponent", "document", "encodeURI", "encodeURIComponent", "escape",
    "exports", "fetch", "globalThis", "isFinite", "isNaN", "location", "module", "navigator", "parseFloat", "parseInt", "performance",
    "process", "queueMicrotask", "require", "self", "setInterval", "setTimeout", "structuredClone", "unescape", "window",
];

/// The `.member` after the name at `span`, as in `Object.keys`.
fn member_after(file: &SourceFile, span: Span) -> Option<String> {
    let rest = file.text.get(span.hi as usize..)?;
    let rest = rest.strip_prefix('.')?;
    let m: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$').collect();
    (!m.is_empty()).then_some(m)
}

fn between<'m>(s: &'m str, open: &str, close: &str) -> Option<&'m str> {
    let a = s.find(open)? + open.len();
    let b = s[a..].find(close)? + a;
    Some(&s[a..b])
}

/// A short single-line form of a source snippet.
fn short(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 48 { one.chars().take(47).collect::<String>() + "…" } else { one }
}

fn classify_name(name: &str, span: Span, file: &SourceFile, names: &ModuleNames) -> (String, String) {
    let with_member = |n: &str| member_after(file, span).map(|m| format!("{n}.{m}")).unwrap_or_else(|| n.to_string());
    if name == "arguments" {
        return ("`arguments`".into(), String::new());
    }
    if names.imports.contains(name) {
        return ("an imported name".into(), name.into());
    }
    if let Some(kind) = names.values.get(name) {
        let reason = match *kind {
            "class" => "a module-level class",
            "enum" => "a module-level enum",
            "namespace" => "a namespace",
            "declare" => "an ambient (`declare`d) name",
            _ => "a module-level variable or constant",
        };
        return (reason.into(), with_member(name));
    }
    if GLOBALS.contains(&name) {
        return (format!("the global `{name}`"), with_member(name));
    }
    ("an undeclared name".into(), name.into())
}

/// The reason and detail of a rejection, for ranking.
fn classify(d: &Diagnostic, key: Option<&(String, String)>, file: &SourceFile, names: &ModuleNames) -> (String, String) {
    if let Some((r, k)) = key {
        return (r.clone(), k.clone());
    }
    let m = d.message.as_str();
    let s = |x: &str| (x.to_string(), String::new());
    match d.code {
        c if c == codes::UNSUPPORTED => {
            let what = m.strip_suffix(" is not supported in a \"use native\" function").unwrap_or(m);
            if let Some(rest) = what.strip_prefix("the property `") {
                let (prop, on) = rest.split_once("` on ").unwrap_or((rest, "a value"));
                return (format!("a property of {on}"), prop.into());
            }
            if let Some(rest) = what.strip_prefix("calling `") {
                let (method, on) = rest.split_once("` on ").unwrap_or((rest, "a value"));
                return (format!("a method call on {on}"), method.into());
            }
            if let Some(rest) = what.strip_prefix("`Math.") {
                let f = rest.split('`').next().unwrap_or("");
                if rest.contains(" with ") {
                    return ("`Math.min`/`Math.max` with other than 2 arguments".into(), format!("Math.{f}"));
                }
                return ("a `Math` function other than floor, trunc, abs, min and max".into(), format!("Math.{f}"));
            }
            s(what)
        }
        c if c == codes::MISSING_TYPE => {
            if m.starts_with("parameter of") {
                s("a parameter without a type annotation")
            } else {
                s("a missing return type annotation")
            }
        }
        c if c == codes::UNINITIALIZED => s("`let` without an initializer"),
        c if c == codes::DUPLICATE => s("a duplicate declaration"),
        c if c == codes::LOOSE_EQUALITY => s("loose equality (`==`, `!=`)"),
        c if c == codes::UNKNOWN_NAME => {
            let name = between(m, "`", "`").unwrap_or("");
            classify_name(name, d.span, file, names)
        }
        c if c == codes::CALLS_NON_NATIVE => s("a call to a function without \"use native\""),
        c if c == codes::TDZ => s("use before declaration"),
        c if c == codes::CONST_ASSIGN => s("assignment to a `const`"),
        c if c == codes::ARITY => s("a call with the wrong number of arguments"),
        c if c == codes::TYPE => {
            if let Some(t) = m.strip_prefix("expected a number, found ") {
                (format!("a number operation on {t}"), String::new())
            } else if m.contains("returns one of its operands") {
                s("`&&`/`||` on non-boolean values")
            } else if m.starts_with("the branches have different types") {
                s("`?:` with branches of different types")
            } else if m.starts_with("comparing ") {
                ("`===` between different types".into(), m.trim_start_matches("comparing ").trim_end_matches(" with `===`").into())
            } else if m.starts_with("`return;` yields") {
                s("`return;` in a function that returns a value")
            } else if m.starts_with("`++`/`--` needs a number") {
                s("`++`/`--` on a non-number")
            } else if let Some(rest) = m.strip_prefix("expected ") {
                ("a type mismatch".into(), rest.into())
            } else {
                s(m)
            }
        }
        c if c == codes::MAYBE_UNDEFINED => s("a possibly-undefined element read used as a number"),
        c if c == codes::MISSING_RETURN => s("a path that falls off the end without `return`"),
        c if c == codes::CONTRACT => s("a malformed contract directive"),
        c if c == codes::PARSE => s("a syntax error"),
        _ => s(m),
    }
}

// ---- keys for diagnostics whose message is too general ----------------------

const TYPED_ARRAYS: &[&str] = &[
    "Int8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array", "BigInt64Array",
    "BigUint64Array",
];

const UTILITY_TYPES: &[&str] = &[
    "Record", "Partial", "Readonly", "Required", "Pick", "Omit", "NonNullable", "ReturnType", "Parameters", "Exclude", "Extract", "InstanceType",
    "Awaited", "ConstructorParameters", "ThisParameterType", "OmitThisParameter", "Uppercase", "Lowercase", "Capitalize", "Uncapitalize",
];

/// The reason for an unsupported type annotation.
pub(crate) fn type_key(lw: &Lowerer, t: &ast::TSType) -> (String, String) {
    use ast::TSType as T;
    let snippet = || short(lw.file.snippet(sp(t.span())));
    let s = |x: &str| (x.to_string(), String::new());
    match t {
        T::TSStringKeyword(_) => s("the type `string`"),
        T::TSAnyKeyword(_) => s("the type `any`"),
        T::TSUnknownKeyword(_) => s("the type `unknown`"),
        T::TSNullKeyword(_) => s("the type `null`"),
        T::TSUndefinedKeyword(_) => s("the type `undefined` alone"),
        T::TSBigIntKeyword(_) => s("the type `bigint`"),
        T::TSSymbolKeyword(_) => s("the type `symbol`"),
        T::TSObjectKeyword(_) => s("the type `object`"),
        T::TSNeverKeyword(_) => s("the type `never`"),
        T::TSVoidKeyword(_) => s("`void` outside a return type"),
        T::TSBooleanKeyword(_) | T::TSNumberKeyword(_) => s("an unsupported type"),
        T::TSThisType(_) => s("the type `this`"),
        T::TSArrayType(_) => ("an array type".into(), snippet()),
        T::TSTypeOperatorType(o) => match (o.operator, &o.type_annotation) {
            (ast::TSTypeOperatorOperator::Readonly, T::TSArrayType(_) | T::TSTupleType(_)) => ("an array type".into(), snippet()),
            (ast::TSTypeOperatorOperator::Keyof, _) => ("a `keyof` type".into(), snippet()),
            _ => ("a type operator (`unique`, `readonly`)".into(), snippet()),
        },
        T::TSTupleType(_) | T::TSNamedTupleMember(_) => ("a tuple type".into(), snippet()),
        T::TSTypeLiteral(_) => s("an object type literal"),
        T::TSFunctionType(_) | T::TSConstructorType(_) => s("a function type"),
        T::TSLiteralType(_) | T::TSTemplateLiteralType(_) => ("a literal type".into(), snippet()),
        T::TSTypePredicate(_) => s("a type predicate (`x is T`)"),
        T::TSIntersectionType(_) => ("an intersection type".into(), snippet()),
        T::TSTypeQuery(_) => ("a `typeof` type".into(), snippet()),
        T::TSIndexedAccessType(_) => ("a computed type (indexed, conditional, mapped or `infer`)".into(), "indexed".into()),
        T::TSConditionalType(_) => ("a computed type (indexed, conditional, mapped or `infer`)".into(), "conditional".into()),
        T::TSMappedType(_) => ("a computed type (indexed, conditional, mapped or `infer`)".into(), "mapped".into()),
        T::TSInferType(_) => ("a computed type (indexed, conditional, mapped or `infer`)".into(), "infer".into()),
        T::TSImportType(_) => s("an `import()` type"),
        T::TSParenthesizedType(p) => type_key(lw, &p.type_annotation),
        T::TSTypeReference(r) => {
            let full = lw.file.snippet(sp(r.type_name.span())).to_string();
            let name = full.as_str();
            let generic = r.type_arguments.is_some();
            if lw.type_params.contains(name) {
                return ("a type parameter".into(), name.into());
            }
            let n = |x: &str| (x.to_string(), name.to_string());
            match name {
                "Uint8Array" if generic => ("`Uint8Array<…>` with type arguments".into(), snippet()),
                "Array" | "ReadonlyArray" => ("an array type".into(), snippet()),
                _ if TYPED_ARRAYS.contains(&name) => n("a typed array other than `Uint8Array`"),
                "ArrayBuffer" | "SharedArrayBuffer" | "ArrayBufferLike" | "DataView" | "ArrayLike" | "ArrayBufferView" | "BufferSource" | "Buffer" => {
                    n("`ArrayBuffer`, `DataView`, `ArrayLike` or `Buffer`")
                }
                _ if UTILITY_TYPES.contains(&name) => n("a utility type (`Record`, `Partial`, …)"),
                "Promise" | "PromiseLike" => s("a `Promise`"),
                "Map" | "Set" | "WeakMap" | "WeakSet" | "ReadonlyMap" | "ReadonlySet" => n("a `Map` or `Set`"),
                "Date" => s("the type `Date`"),
                "RegExp" | "RegExpMatchArray" | "RegExpExecArray" => n("a `RegExp` type"),
                "Function" | "CallableFunction" | "NewableFunction" => s("a function type"),
                "String" | "Number" | "Boolean" | "Object" | "Symbol" | "BigInt" => n("a boxed primitive type (`String`, `Number`, …)"),
                "Iterable" | "Iterator" | "IterableIterator" | "Generator" | "AsyncIterable" | "AsyncIterator" | "AsyncGenerator" | "AsyncIterableIterator" => {
                    n("an iterator or generator type")
                }
                _ if name.ends_with("Error") && !lw.type_decls.contains_key(name) => n("an `Error` type"),
                _ => match lw.type_decls.get(name).copied() {
                    Some("enum") => n("an enum type"),
                    Some("interface") => n("an interface type"),
                    Some("alias") => n("a type alias"),
                    Some("class") => n("a class type"),
                    Some("imported") => n("an imported type"),
                    _ if name.contains('.') => n("a namespaced type (`ns.T`)"),
                    _ => n("a global or undeclared type"),
                },
            }
        }
        _ => ("an unsupported type".into(), snippet()),
    }
}

/// The reason for an unsupported union type.
pub(crate) fn union_key(lw: &Lowerer, u: &ast::TSUnionType) -> (String, String) {
    use ast::TSType as T;
    let extra: Vec<&T> = u.types.iter().filter(|m| !matches!(m, T::TSNumberKeyword(_) | T::TSUndefinedKeyword(_))).collect();
    let detail = short(lw.file.snippet(sp(u.span)));
    let reason = if !extra.is_empty() && extra.iter().all(|m| matches!(m, T::TSNullKeyword(_))) {
        "a nullable type (`T | null`)"
    } else if u.types.iter().all(|m| matches!(m, T::TSLiteralType(_) | T::TSTemplateLiteralType(_))) {
        "a union of literal types"
    } else {
        "a union type other than `number | undefined`"
    };
    (reason.into(), detail)
}

/// The reason for an unsupported statement that has no specific message.
pub(crate) fn stmt_key(s: &Statement) -> &'static str {
    match s {
        Statement::ClassDeclaration(_) => "a nested class",
        Statement::TSTypeAliasDeclaration(_) | Statement::TSInterfaceDeclaration(_) => "a local type declaration",
        Statement::TSEnumDeclaration(_) => "a local enum",
        Statement::DebuggerStatement(_) => "`debugger`",
        Statement::WithStatement(_) => "`with`",
        _ => "another statement",
    }
}

/// The reason for an unsupported expression that has no specific message.
pub(crate) fn expr_key(e: &Expression) -> (String, String) {
    let s = |x: &str| (x.to_string(), String::new());
    match e {
        Expression::ThisExpression(_) => s("`this`"),
        Expression::ChainExpression(_) => s("optional chaining (`?.`)"),
        Expression::AwaitExpression(_) => s("`await`"),
        Expression::RegExpLiteral(_) => s("a regular expression literal"),
        Expression::ClassExpression(_) => s("a class expression"),
        Expression::TaggedTemplateExpression(_) => s("a tagged template"),
        Expression::Super(_) => s("`super`"),
        Expression::YieldExpression(_) => s("`yield`"),
        Expression::ImportMeta(_) | Expression::NewTarget(_) => s("`import.meta` or `new.target`"),
        Expression::ImportExpression(_) => s("dynamic `import()`"),
        Expression::PrivateInExpression(_) => s("`#field in obj`"),
        Expression::JSXElement(_) | Expression::JSXFragment(_) => s("JSX"),
        Expression::PrivateFieldExpression(_) => s("a private field (`#x`)"),
        Expression::TSInstantiationExpression(_) => s("an instantiation expression (`f<T>`)"),
        Expression::SequenceExpression(_) => s("the comma operator"),
        Expression::CallExpression(_) => s("calling the result of a call"),
        Expression::ComputedMemberExpression(_) => s("a computed member (`o[k]`)"),
        Expression::StaticMemberExpression(_) => s("a member (`o.f`)"),
        Expression::ParenthesizedExpression(p) => expr_key(&p.expression),
        _ => s("another expression"),
    }
}

/// The reason for assigning to something other than a local.
pub(crate) fn target_key(t: &ast::AssignmentTarget, _verb: &str) -> &'static str {
    use ast::AssignmentTarget as A;
    match t {
        A::StaticMemberExpression(_) => "assigning to a property (`o.x = …`)",
        A::ComputedMemberExpression(_) => "assigning to an element (`a[i] = …`)",
        A::PrivateFieldExpression(_) => "assigning to a private field",
        A::ArrayAssignmentTarget(_) | A::ObjectAssignmentTarget(_) => "a destructuring assignment",
        _ => "assigning to something other than a local variable",
    }
}

/// The reason for `++`/`--` on something other than a local.
pub(crate) fn simple_target_key(t: &ast::SimpleAssignmentTarget) -> &'static str {
    use ast::SimpleAssignmentTarget as A;
    match t {
        A::StaticMemberExpression(_) => "updating a property (`o.x++`)",
        A::ComputedMemberExpression(_) => "updating an element (`a[i]++`)",
        A::PrivateFieldExpression(_) => "updating a private field",
        _ => "updating something other than a local variable",
    }
}
