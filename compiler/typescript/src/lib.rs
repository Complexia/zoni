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

pub mod analyze;
mod diagnostics;
mod early;
mod package;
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
    /// The parameters' types as callers pass them: `number | undefined`
    /// for an optional or default parameter.
    params: Vec<TsTy>,
    ret: TsTy,
    /// How many arguments a call must pass: the parameters up to the last
    /// one that is neither optional nor has a default. Each missing one is
    /// `undefined`.
    required: usize,
}

/// The parts of a signature that could be read, for a function whose
/// signature was rejected (analysis only: its body is still checked for
/// further blockers).
#[derive(Clone)]
struct PartialSig {
    params: Vec<Option<TsTy>>,
    ret: Option<TsTy>,
}

/// The body of a function-like declaration.
#[derive(Clone, Copy)]
enum FnBody<'a> {
    Block(&'a ast::FunctionBody<'a>),
    /// An arrow function's expression body, which it returns.
    Expr(&'a Expression<'a>),
}

/// A function-like declaration: a function declaration, or (for
/// `zoni analyze`) an arrow function or function expression bound to a
/// `const`, or a class method.
#[derive(Clone)]
struct FnLike<'a> {
    /// The Core name: `f`, or `Class.method` for a method.
    name: String,
    span: oxc_span::Span,
    params: &'a ast::FormalParameters<'a>,
    return_type: Option<&'a ast::TSTypeAnnotation<'a>>,
    type_parameters: Option<&'a ast::TSTypeParameterDeclaration<'a>>,
    body: Option<FnBody<'a>>,
    is_async: bool,
    is_generator: bool,
    exported: bool,
    /// The index of the top-level statement that declares it.
    order: usize,
    /// A function declaration, which can be called before its statement
    /// runs. Other candidates exist only once their statement has run.
    hoisted: bool,
    /// A class method (analysis): class bodies are strict mode code, and a
    /// method's parameters must have distinct names.
    method: bool,
    /// An arrow function (analysis), whose parameters must have distinct
    /// names even in sloppy mode code.
    arrow: bool,
}

impl<'a> FnLike<'a> {
    fn function(f: &'a ast::Function<'a>, name: String, exported: bool) -> Self {
        FnLike {
            name,
            span: f.span,
            params: &f.params,
            return_type: f.return_type.as_deref(),
            type_parameters: f.type_parameters.as_deref(),
            body: f.body.as_deref().map(FnBody::Block),
            is_async: f.r#async,
            is_generator: f.generator,
            exported,
            order: 0,
            hoisted: true,
            method: false,
            arrow: false,
        }
    }
    fn directives(&self) -> &'a [ast::Directive<'a>] {
        match self.body {
            Some(FnBody::Block(b)) => &b.directives,
            _ => &[],
        }
    }
    /// The body has a `"use strict"` directive (see `has_use_strict`).
    fn use_strict(&self) -> bool {
        match self.body {
            Some(FnBody::Block(b)) => has_use_strict(&b.directives, &b.statements),
            _ => false,
        }
    }
}

/// Translate every `"use native"` function in `file`.
pub fn lower(file: &SourceFile) -> Lowered {
    if let Some(d) = unstripped_extension(&file.name) {
        return Lowered { module: Module { name: file.name.clone(), ..Default::default() }, diagnostics: vec![d], skipped: vec![] };
    }
    let allocator = Allocator::default();
    let (ret, loading) = parse_file(&allocator, file);
    let mut diags = vec![];
    for d in ret.diagnostics.iter() {
        let span = d.labels.first().map(|l| Span::new(l.offset() as u32, (l.offset() + l.len()) as u32)).unwrap_or_default();
        diags.push(Diagnostic::error(codes::PARSE, span, format!("TypeScript syntax error: {}", d.message)));
    }
    let module = Module { name: file.name.clone(), ..Default::default() };
    if diags.is_empty() {
        diags = node_load_errors(&ret, &loading);
    }
    if !diags.is_empty() {
        return Lowered { module, diagnostics: diags, skipped: vec![] };
    }

    // Collect top-level functions.
    let mut fns: Vec<FnLike> = vec![];
    for (order, stmt) in ret.program.body.iter().enumerate() {
        match stmt {
            Statement::FunctionDeclaration(f) => fns.push(FnLike { order, ..FnLike::function(f, fn_name(f), false) }),
            Statement::ExportDeclaration(e) => {
                if let ast::Declaration::FunctionDeclaration(f) = &e.declaration {
                    fns.push(FnLike { order, ..FnLike::function(f, fn_name(f), true) });
                }
            }
            _ => {}
        }
    }
    let mut lw = Lowerer::new(file, diags);
    lw.consts = module_constants(&ret.program);
    lw.module_names = module_value_names(&ret.program);
    lw.set_loading(&ret.program, &loading);
    let mut skipped = vec![];
    let mut native = vec![];
    for f in fns {
        if is_native(&f) {
            native.push(f);
        } else {
            lw.non_native.insert(f.name.clone());
            skipped.push(f.name);
        }
    }
    lower_functions(lw, module, &native, skipped)
}

/// Signatures, then bodies, then the Core checker: the native functions
/// `native` of one file.
fn lower_functions(mut lw: Lowerer, mut module: Module, native: &[FnLike], skipped: Vec<String>) -> Lowered {
    // Signatures first so that functions can call each other in any order.
    for (i, f) in native.iter().enumerate() {
        let name = f.name.clone();
        if let Some(sig) = lw.signature(f, i as FnId) {
            if lw.sigs.insert(name.clone(), sig).is_some() || lw.pending.contains_key(&name) {
                lw.diags.push(Diagnostic::error(codes::DUPLICATE, sp(f.span), format!("`{name}` is declared twice")));
            }
        }
    }
    if !lw.diags.iter().any(|d| d.is_error()) {
        let refs: Vec<&FnLike> = native.iter().collect();
        lw.infer_returns(&refs, |_, _| {});
    }
    if lw.diags.iter().any(|d| d.is_error()) {
        return Lowered { module, diagnostics: lw.diags, skipped };
    }
    for f in native {
        let Some(func) = lw.function(f) else { continue };
        module.functions.push(func);
        // An argument that may be `undefined` has no command-line form, so
        // an executable cannot call this function directly.
        let maybe_undefined = lw.sigs.get(&f.name).is_some_and(|s| s.params.contains(&TsTy::NumberOrUndefined));
        if f.exported && maybe_undefined {
            lw.diags.push(
                Diagnostic::warning(
                    codes::NO_ENTRY,
                    sp(f.span),
                    format!("`{}` has a parameter that can be `undefined`, so it is not an entry point of an executable", f.name),
                )
                .with_note("`zoni build`, `zoni run` and `zoni diff` pass only numbers, booleans and byte arrays")
                .with_help("call it from another exported native function"),
            );
        }
    }
    let ok = !lw.diags.iter().any(|d| d.is_error());
    // Only with every function translated: a call in a module that lacks one
    // names a function that is not there.
    if ok {
        lw.diags.extend(clause_writes(&module).into_iter().map(|(_, d)| d));
    }
    let ok = !lw.diags.iter().any(|d| d.is_error());
    if ok {
        lw.diags.extend(zoni_core::check::check_module(&module));
    }
    Lowered { module, diagnostics: lw.diags, skipped }
}

/// A clause describes the function and never runs, so it cannot write: an
/// error for each call in one to a function that does, with the index of the
/// function it is in.
fn clause_writes(m: &Module) -> Vec<(usize, Diagnostic)> {
    let stores = zoni_core::ir::stores(m);
    if !stores.contains(&true) {
        return vec![];
    }
    let mut out = vec![];
    for (i, f) in m.functions.iter().enumerate() {
        for (span, g) in zoni_core::check::storing_clause_calls(m, f, &stores) {
            let d = Diagnostic::error(codes::CONTRACT, span, format!("a contract clause cannot call `{}`, which writes to a byte array", m.functions[g as usize].name))
                .with_note("clauses are never executed, so they can only read");
            out.push((i, d));
        }
    }
    out
}

fn fn_name(f: &ast::Function) -> String {
    f.id.as_ref().map(|i| i.name.as_str().to_string()).unwrap_or_default()
}

fn is_native(f: &FnLike) -> bool {
    f.directives().iter().any(|d| d.directive.as_str() == "use native")
}

fn sp(s: oxc_span::Span) -> Span {
    Span::new(s.start, s.end)
}

struct Lowerer<'s> {
    file: &'s SourceFile,
    diags: Vec<Diagnostic>,
    sigs: HashMap<String, Sig>,
    non_native: HashSet<String>,
    /// Analysis mode (`zoni analyze`): keep going after an error, to find
    /// every blocker of a function. Only failure paths behave differently,
    /// so whether a function is accepted does not change.
    collect: bool,
    /// Analysis: native candidates whose signature was rejected, with the
    /// parts that could be read.
    partial: HashMap<String, PartialSig>,
    /// Calls between native functions (caller, callee), including calls to
    /// rejected candidates in analysis mode.
    calls: Vec<(String, String)>,
    /// A finer reason (and detail) for some diagnostics, by index in
    /// `diags`, for the analysis report.
    keys: HashMap<usize, (String, String)>,
    /// Analysis: type parameters in scope, and the file's own type
    /// declarations (name → kind), to classify unsupported types.
    type_params: HashSet<String>,
    type_decls: HashMap<String, &'static str>,
    /// Analysis: the candidate is an arrow function or function expression
    /// bound to a `const` with a type annotation, which types it.
    contextual: bool,
    /// Uses of rejected bindings that were not checked (they were reported
    /// where the binding was declared). In analysis, a function with such
    /// uses may have blockers that were not seen.
    hidden: usize,
    /// Functions without a return type annotation whose return type is not
    /// inferred yet: the signature if the rest of it was accepted.
    pending: HashMap<String, Option<Sig>>,
    /// While inferring a return type: the body calls a function in
    /// `pending`, so the inference has to wait for it.
    blocked_on_pending: bool,
    /// The file's top-level `const` bindings of number and boolean literals.
    consts: HashMap<String, ModuleConst>,
    /// Every name the file declares or imports at the top level. Such a
    /// name hides a global of the same name (`Math`, `Number`, `NaN`).
    module_names: HashSet<String>,
    /// The file is parsed with the module goal (`Loading::module_goal`):
    /// no code in it may bind a reserved word.
    module: bool,
    /// Where `await` becomes reserved (`Loading::await_from`).
    await_from: u32,
    /// The whole file is strict mode code: an ES module, or a file whose
    /// directive prologue has `"use strict"`.
    strict_file: bool,
    /// Type stripping's parser reads the whole file as strict mode code:
    /// its first statement starts with `"use strict"` (`early::swc_use_strict`).
    swc_strict_file: bool,
    /// The file is an ES module.
    esm: bool,
}

/// A top-level `const` bound to a number or boolean literal, which a native
/// function reads as that literal.
#[derive(Clone, Copy)]
struct ModuleConst {
    value: ConstValue,
    /// The index of its top-level statement.
    order: usize,
    /// No code can run in the module before its declaration: the module
    /// imports nothing that is evaluated (so no import cycle can call into
    /// it first), and every earlier top-level statement only declares
    /// things. A function declaration, which is hoisted, may read it only
    /// then; otherwise a call during the module's evaluation could read it
    /// before it is initialized, which throws in JavaScript.
    initialized_first: bool,
}

#[derive(Clone, Copy)]
enum ConstValue {
    Number(f64),
    Boolean(bool),
}

/// The top-level `const` bindings of `program` that native functions can
/// read: `const X = <number or boolean literal>`, possibly exported, with
/// no type annotation or the matching `number`/`boolean`.
fn module_constants(program: &ast::Program) -> HashMap<String, ModuleConst> {
    let evaluates_imports = program.body.iter().any(|s| match s {
        Statement::ImportDeclaration(i) => i.import_kind != ast::ImportOrExportKind::Type,
        Statement::ExportFromDeclaration(e) => e.export_kind != ast::ImportOrExportKind::Type,
        Statement::ExportAllDeclaration(e) => e.export_kind != ast::ImportOrExportKind::Type,
        Statement::TSImportEqualsDeclaration(_) => true,
        _ => false,
    });
    let mut out = HashMap::new();
    let mut quiet = !evaluates_imports;
    for (order, s) in program.body.iter().enumerate() {
        let decl = match s {
            Statement::VariableDeclaration(d) => Some(&**d),
            Statement::ExportDeclaration(e) => match &e.declaration {
                ast::Declaration::VariableDeclaration(d) => Some(&**d),
                _ => None,
            },
            _ => None,
        };
        if let Some(d) = decl.filter(|d| d.kind == ast::VariableDeclarationKind::Const && !d.declare) {
            // Declarators run in order: in `const Y = f(1), X = 3`, `f`
            // runs before `X` is initialized.
            let mut quiet_here = quiet;
            for v in &d.declarations {
                let before = quiet_here;
                quiet_here &= inert_declarator(v);
                let ast::BindingPattern::BindingIdentifier(id) = &v.id else { continue };
                let Some(value) = v.init.as_ref().and_then(literal_value) else { continue };
                let annotated = v.type_annotation.as_ref().map(|a| &a.type_annotation);
                let fits = match (annotated, value) {
                    (None, _) => true,
                    (Some(ast::TSType::TSNumberKeyword(_)), ConstValue::Number(_)) => true,
                    (Some(ast::TSType::TSBooleanKeyword(_)), ConstValue::Boolean(_)) => true,
                    _ => false,
                };
                // TypeScript rejects declarations of these names.
                let name = id.name.as_str();
                if fits && !matches!(name, "undefined" | "NaN" | "Infinity") {
                    out.insert(name.to_string(), ModuleConst { value, order, initialized_first: before });
                }
            }
        }
        quiet &= declares_only(s);
    }
    out
}

/// How Node loads a file, which decides the early errors JavaScript
/// reports in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleKind {
    /// An ES module: strict mode code throughout, and its top-level
    /// function declarations are lexical, like `let`.
    Esm,
    /// CommonJS: the file is the body of a function, in sloppy mode unless
    /// it (or a function, or a class body) says so with `"use strict"`, and
    /// its top-level function declarations are `var`-like.
    CommonJs,
}

/// How Node loads a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loading {
    /// How the stripped code is evaluated.
    pub kind: ModuleKind,
    /// The code is parsed with the module goal: it is an ES module, or it
    /// has an `import` or `export` statement (an `import .. = ..` included),
    /// type-only ones included. Node's type stripping parses such a file as
    /// a module whatever its kind, and rejects a reserved word used as a
    /// binding anywhere in it, even when the stripped code runs as
    /// CommonJS (`await` only from the first such statement on, see
    /// `await_from`).
    pub module_goal: bool,
    /// The file has an `import` or `export` statement (type-only ones and
    /// `import .. = ..` included). Type stripping's parser (swc) then parses
    /// it as a module, and checks the names that TypeScript-only
    /// declarations bind as strict mode code; it parses any other file, an
    /// `.mts` one included, as a script.
    pub imports: bool,
    /// The offset from which type stripping's parser (swc) does not accept
    /// `await` as a name: the start of the first `import` or `export`
    /// statement (as `imports` counts them), or `u32::MAX` without one.
    /// swc reads the code before that statement as a script (where `await`
    /// is a name), while its strict mode errors there are reported all the
    /// same. (V8 reserves `await` in all of an ES module's code it runs.)
    pub await_from: u32,
    /// Why Node refuses to load the file before running it: the nearest
    /// `package.json` cannot be read, or is not a valid package config, or
    /// (for a file it loads as an ES module because of that package config
    /// or by syntax detection) its `"exports"` or `"imports"` is not valid
    /// JSON.
    pub package_error: Option<String>,
}

/// The module kind that `name`'s extension or package scope declares, as
/// Node decides it for the file's real path (symbolic links resolved).
struct Declared {
    /// `.mts`/`.mjs` are ES modules, `.cts`/`.cjs` CommonJS, and any other
    /// file takes the `"type"` (`"module"` or `"commonjs"`) of the nearest
    /// `package.json` above it. `None`, for Node's syntax detection, when
    /// that `package.json` has no such `"type"`, or there is none.
    kind: Option<ModuleKind>,
    /// Why Node refuses to load the file: the nearest `package.json`
    /// cannot be read or is not a valid package config (see
    /// `package::read`).
    error: Option<String>,
    /// Why Node fails to import the file (a `.ts` file: Node's ES module
    /// loader looks up its package config, and with it parses `"exports"`
    /// and `"imports"`): the package config's `"exports"` or `"imports"`
    /// is not valid JSON (`package::PackageConfig::json_error`). A `.ts`
    /// CommonJS file run directly (`node f.ts`) loads anyway; one that is
    /// imported, or that is an ES module, does not.
    import_error: Option<String>,
}

/// `name`'s real path (symbolic links resolved), which Node goes by, or
/// `name` if it cannot be resolved.
fn real_name(name: &str) -> String {
    std::fs::canonicalize(name).ok().and_then(|p| p.to_str().map(str::to_string)).unwrap_or_else(|| name.to_string())
}

fn declared_module_kind(name: &str) -> Declared {
    let path = std::fs::canonicalize(name).or_else(|_| std::path::absolute(name));
    let real = path.as_ref().ok().and_then(|p| p.to_str()).unwrap_or(name);
    let by_extension = |kind| Declared { kind: Some(kind), error: None, import_error: None };
    if real.ends_with(".mts") || real.ends_with(".mjs") {
        return by_extension(ModuleKind::Esm);
    }
    if real.ends_with(".cts") || real.ends_with(".cjs") {
        return by_extension(ModuleKind::CommonJs);
    }
    let mut declared = Declared { kind: None, error: None, import_error: None };
    let Ok(path) = path else { return declared };
    let mut dir = path.parent();
    while let Some(d) = dir {
        let p = d.join("package.json");
        if p.is_file() {
            match std::fs::read(&p) {
                Err(e) => declared.error = Some(format!("the package config {} cannot be read ({e})", p.display())),
                Ok(bytes) => match package::read(&bytes) {
                    Err(e) => declared.error = Some(format!("the package config {} is invalid ({e})", p.display())),
                    Ok(cfg) => {
                        declared.kind = match cfg.kind {
                            Some("module") => Some(ModuleKind::Esm),
                            Some(_) => Some(ModuleKind::CommonJs),
                            None => None,
                        };
                        declared.import_error = cfg.json_error().map(|e| format!("the package config {} cannot be used to import a `.ts` file: {e}", p.display()));
                    }
                },
            }
            return declared;
        }
        dir = d.parent();
    }
    declared
}

/// The parameters of the function CommonJS wraps a module in. A lexical
/// top-level declaration of one is a `SyntaxError` in CommonJS, and makes
/// Node's syntax detection load the file as an ES module.
const COMMONJS_WRAPPER: [&str; 5] = ["require", "module", "exports", "__filename", "__dirname"];

/// Parse `file` as Node loads it, and say how: see `declared_module_kind`.
/// Otherwise, as Node's syntax detection does, a file is an ES module if it
/// has an `import` or `export` statement that type stripping keeps (not
/// `import type`, `export type` or `export interface`), `import.meta`, a
/// lexical top-level declaration of a CommonJS wrapper parameter, or a
/// top-level `await` (it parses as a module but not as a script); else it
/// is CommonJS. A CommonJS file is parsed as a script, which, like Node's
/// type stripping, rejects a top-level `return`.
///
/// Node strips one byte order mark before it reads a hashbang, so a file
/// that starts with both is parsed with the two replaced by a comment of
/// the same length (oxc only accepts a hashbang at offset 0). oxc refuses
/// `import type X = Q.T` ("An import alias cannot use 'import type'"),
/// which Node's type stripping erases; that one diagnostic is dropped, and
/// the declaration stays in the tree as a type-only import. So are the
/// other grammar errors type stripping does not report
/// (`early::swc_accepts`).
pub(crate) fn parse_file<'a>(allocator: &'a Allocator, file: &'a SourceFile) -> (oxc_parser::ParserReturn<'a>, Loading) {
    let base = if real_name(&file.name).ends_with(".tsx") { SourceType::tsx() } else { SourceType::ts() };
    let text: &'a str = match file.text.strip_prefix("\u{feff}#!") {
        Some(rest) => allocator.alloc_str(&format!("//   {rest}")),
        None => &file.text,
    };
    let parse = |module: bool| {
        let mut ret = Parser::new(allocator, text, if module { base.with_module(true) } else { base.with_script(true) }).parse();
        ret.diagnostics.retain(|d| d.message != "An import alias cannot use 'import type'");
        // oxc refuses a reserved word in a type-only import without `as`
        // (`import type { yield } from ".."`), which Node's type stripping
        // accepts and erases.
        let unchecked: HashSet<u32> = type_only_shorthand_imports(&ret.program).map(|s| s.start).collect();
        ret.diagnostics.retain(|d| d.labels.first().is_none_or(|l| !unchecked.contains(&(l.offset() as u32))));
        let erased = early::erased(&ret.program);
        ret.diagnostics.retain(|d| !early::swc_accepts(&d.message, d.labels.first().map(|l| (l.offset() as usize, l.len() as usize)), text, &erased));
        ret
    };
    let declared = declared_module_kind(&file.name);
    let (ret, kind) = match declared.kind {
        Some(ModuleKind::Esm) => (parse(true), ModuleKind::Esm),
        Some(ModuleKind::CommonJs) => (parse(false), ModuleKind::CommonJs),
        None => {
            let module = parse(true);
            if esm_syntax(&module).is_some() || redeclares_wrapper(&module.program) {
                (module, ModuleKind::Esm)
            } else {
                let script = parse(false);
                if script.diagnostics.is_empty() || !module.diagnostics.is_empty() {
                    (script, ModuleKind::CommonJs)
                } else {
                    (module, ModuleKind::Esm)
                }
            }
        }
    };
    // Type stripping parses as a module a file with any import or export
    // statement, type-only ones, `import x = require(..)` and
    // `import type x = A.B` included (the last two are not
    // `ModuleDeclaration`s in oxc).
    let imports = ret.program.body.iter().any(is_import_or_export);
    let module_goal = kind == ModuleKind::Esm || imports;
    let package_error = declared.error.or(declared.import_error);
    let await_from = ret.program.body.iter().find(|s| is_import_or_export(s)).map_or(u32::MAX, |s| s.span().start);
    (ret, Loading { kind, module_goal, imports, await_from, package_error })
}

/// The local names of the type-only import specifiers without `as`
/// (`import type { T } ..`, `import { type T } ..`), which type stripping's
/// parser does not check as names.
pub(crate) fn type_only_shorthand_imports<'b>(program: &'b ast::Program) -> impl Iterator<Item = oxc_span::Span> + 'b {
    program.body.iter().filter_map(|s| if let Statement::ImportDeclaration(i) = s { Some(i) } else { None }).flat_map(|i| {
        i.specifiers.iter().flatten().filter_map(move |spec| match spec {
            ast::ImportDeclarationSpecifier::ImportSpecifier(x)
                if (i.import_kind == ast::ImportOrExportKind::Type || x.import_kind == ast::ImportOrExportKind::Type) && x.imported.span() == x.local.span =>
            {
                Some(x.local.span)
            }
            _ => None,
        })
    })
}

/// An `import` or `export` statement, type-only ones, `import x =
/// require(..)` and `import type x = A.B` included (the last two are not
/// `ModuleDeclaration`s in oxc): one makes type stripping parse the file
/// as a module.
fn is_import_or_export(s: &Statement) -> bool {
    s.as_module_declaration().is_some() || matches!(s, Statement::TSImportEqualsDeclaration(_))
}

/// The first `import` or `export` statement that type stripping keeps, or
/// `import.meta`: syntax that makes Node load a file as an ES module, and
/// that a CommonJS file cannot have.
fn esm_syntax(ret: &oxc_parser::ParserReturn) -> Option<oxc_span::Span> {
    let statement = ret.program.body.iter().find(|s| {
        matches!(
            s,
            Statement::ImportDeclaration(_)
                | Statement::ExportDeclaration(_)
                | Statement::ExportDefaultDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportAllDeclaration(_)
        ) && !erased_statement(s)
    });
    statement.map(|s| s.span()).or_else(|| ret.module_record.import_metas.first().copied())
}

/// Whether type stripping erases the statement `s` entirely, leaving no
/// code: a type, an interface, an overload signature, a `declare`
/// declaration, a namespace that holds only types, a type-only import or
/// export (`import type`, `export type`, `import type x = ..`).
fn erased_statement(s: &Statement) -> bool {
    use ast::ImportOrExportKind::Type;
    match s {
        Statement::ImportDeclaration(i) => i.import_kind == Type,
        Statement::ExportDeclaration(e) => erased_declaration(&e.declaration),
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ast::ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => true,
            ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.body.is_none(),
            _ => false,
        },
        Statement::ExportNamedDeclaration(e) => e.export_kind == Type,
        Statement::ExportFromDeclaration(e) => e.export_kind == Type,
        Statement::ExportAllDeclaration(e) => e.export_kind == Type,
        other => other.as_declaration().is_some_and(erased_declaration),
    }
}

/// Whether type stripping erases the declaration `d` (or `export d`).
fn erased_declaration(d: &ast::Declaration) -> bool {
    use ast::Declaration as D;
    match d {
        D::VariableDeclaration(v) => v.declare,
        D::FunctionDeclaration(f) => f.declare || f.body.is_none(),
        D::ClassDeclaration(c) => c.declare,
        D::TSEnumDeclaration(e) => e.declare,
        D::TSNamespaceDeclaration(n) => erased_namespace(n),
        D::TSImportEqualsDeclaration(i) => i.import_kind == ast::ImportOrExportKind::Type,
        D::TSTypeAliasDeclaration(_) | D::TSInterfaceDeclaration(_) | D::TSExternalModuleDeclaration(_) | D::TSGlobalDeclaration(_) => true,
    }
}

/// Whether type stripping erases the namespace `n`: it is `declare`, or
/// it holds only (exported or not) type aliases, interfaces and namespaces
/// like that (not `declare` ones). Node 26 refuses any other namespace
/// ("not supported in strip-only mode").
fn erased_namespace(n: &ast::TSNamespaceDeclaration) -> bool {
    use ast::Declaration as D;
    n.declare
        || match &n.body {
            ast::TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => erased_namespace(inner),
            ast::TSNamespaceDeclarationBody::TSModuleBlock(b) => {
                b.directives.is_empty()
                    && b.body.iter().all(|s| {
                        let d = match s {
                            Statement::ExportDeclaration(e) => Some(&e.declaration),
                            other => other.as_declaration(),
                        };
                        match d {
                            Some(D::TSTypeAliasDeclaration(_) | D::TSInterfaceDeclaration(_)) => true,
                            Some(D::TSNamespaceDeclaration(m)) => !m.declare && erased_namespace(m),
                            _ => false,
                        }
                    })
            }
        }
}

/// Whether `program` declares a CommonJS wrapper parameter with `let`,
/// `const` or `class` at the top level.
fn redeclares_wrapper(program: &ast::Program) -> bool {
    program.body.iter().any(|s| match s.as_declaration() {
        Some(ast::Declaration::VariableDeclaration(v)) => {
            !v.declare
                && v.kind != ast::VariableDeclarationKind::Var
                && v.declarations.iter().any(|x| x.id.get_binding_identifiers().iter().any(|id| COMMONJS_WRAPPER.contains(&id.name.as_str())))
        }
        Some(ast::Declaration::ClassDeclaration(c)) => !c.declare && c.id.as_ref().is_some_and(|id| COMMONJS_WRAPPER.contains(&id.name.as_str())),
        _ => false,
    })
}

/// Whether the directive prologue of a script, function or module body
/// makes its code strict, as V8 sees the code after type stripping. An
/// escaped `"use\x20strict"` does not. oxc ends the prologue (`directives`)
/// at the first statement that is not a plain string literal, but type
/// stripping leaves only whitespace for an erased statement
/// (`type T = ..`, `import type ..`, `declare ..`) and for the TypeScript
/// around a string (`"use strict" as any`, `"use strict" satisfies string`,
/// `"use strict"!`, `"use strict"<T>`), so V8 still sees a prologue there.
/// Parentheses stay, and `("use strict")` is not a directive. (swc, which
/// strips the types, has a rule of its own: `early::swc_use_strict`.)
pub(crate) fn has_use_strict(directives: &[ast::Directive], body: &[Statement]) -> bool {
    if directives.iter().any(|d| d.directive.as_str() == "use strict") {
        return true;
    }
    for s in body {
        if erased_statement(s) {
            continue;
        }
        // A directive is a string literal alone as a statement: not
        // parenthesized, not part of a larger expression.
        let Statement::ExpressionStatement(e) = s else { return false };
        let mut x = &e.expression;
        loop {
            x = match x {
                Expression::TSAsExpression(a) => &a.expression,
                Expression::TSSatisfiesExpression(a) => &a.expression,
                Expression::TSNonNullExpression(a) => &a.expression,
                Expression::TSInstantiationExpression(a) => &a.expression,
                _ => break,
            }
        }
        let Expression::StringLiteral(lit) = x else { return false };
        if lit.raw.as_ref().is_some_and(|r| matches!(r.as_str(), "\"use strict\"" | "'use strict'")) {
            return true;
        }
    }
    false
}

/// Whether binding `name` is an early error: in strict mode code or with
/// the module goal (`Loading::module_goal`), `eval`, `arguments` and the
/// words reserved in strict mode; where `await` is reserved
/// (`Loading::await_from`), `await`.
fn reserved_binding(name: &str, strict: bool, module: bool, await_reserved: bool) -> bool {
    ((strict || module) && matches!(name, "eval" | "arguments" | "implements" | "interface" | "let" | "package" | "private" | "protected" | "public" | "static" | "yield"))
        || (await_reserved && name == "await")
}

/// Whether a `let`, `const` or `class` declaration of `name` is an early
/// error: a reserved binding, or `let` even in sloppy mode code.
fn reserved_lexical(name: &str, strict: bool, module: bool, await_reserved: bool) -> bool {
    name == "let" || reserved_binding(name, strict, module, await_reserved)
}

fn early_error(span: oxc_span::Span, msg: String) -> Diagnostic {
    Diagnostic::error(codes::PARSE, sp(span), format!("{msg} (a SyntaxError in JavaScript)"))
        .with_note("JavaScript rejects the whole module when it is loaded")
}

/// The names that `var` declarations in `s` bind in the enclosing function
/// or module scope: in `s` itself and in nested blocks, loop heads and
/// bodies, but not in nested functions or classes.
fn var_names(s: &Statement, out: &mut Vec<(String, oxc_span::Span)>) {
    let decl = |d: &ast::VariableDeclaration, out: &mut Vec<(String, oxc_span::Span)>| {
        if d.kind == ast::VariableDeclarationKind::Var && !d.declare {
            for x in &d.declarations {
                for id in x.id.get_binding_identifiers() {
                    out.push((id.name.as_str().to_string(), id.span));
                }
            }
        }
    };
    match s {
        Statement::VariableDeclaration(d) => decl(d, out),
        Statement::BlockStatement(b) => b.body.iter().for_each(|s| var_names(s, out)),
        Statement::IfStatement(i) => {
            var_names(&i.consequent, out);
            if let Some(a) = &i.alternate {
                var_names(a, out);
            }
        }
        Statement::ForStatement(f) => {
            if let Some(ast::ForStatementInit::VariableDeclaration(d)) = &f.init {
                decl(d, out);
            }
            var_names(&f.body, out);
        }
        Statement::ForInStatement(f) => {
            if let ast::ForStatementLeft::VariableDeclaration(d) = &f.left {
                decl(d, out);
            }
            var_names(&f.body, out);
        }
        Statement::ForOfStatement(f) => {
            if let ast::ForStatementLeft::VariableDeclaration(d) = &f.left {
                decl(d, out);
            }
            var_names(&f.body, out);
        }
        Statement::WhileStatement(w) => var_names(&w.body, out),
        Statement::DoWhileStatement(w) => var_names(&w.body, out),
        Statement::LabeledStatement(l) => var_names(&l.body, out),
        Statement::WithStatement(w) => var_names(&w.body, out),
        Statement::TryStatement(t) => {
            t.block.body.iter().for_each(|s| var_names(s, out));
            if let Some(h) = &t.handler {
                h.body.body.iter().for_each(|s| var_names(s, out));
            }
            if let Some(f) = &t.finalizer {
                f.body.iter().for_each(|s| var_names(s, out));
            }
        }
        Statement::SwitchStatement(sw) => sw.cases.iter().flat_map(|c| &c.consequent).for_each(|s| var_names(s, out)),
        _ => {}
    }
}

/// The early errors of a file that the parser does not report, and that
/// make JavaScript (or type stripping) reject the file:
///
/// - at the top level, a name declared twice lexically (`let`, `const`,
///   `class`, an import, and in an ES module a function declaration), or
///   declared lexically and with `var` (a `var` anywhere outside nested
///   functions, and in CommonJS a function declaration);
/// - in CommonJS, a lexical top-level declaration of a module wrapper
///   parameter (`require`, `module`, ..), or an `import`, `export` or
///   `import.meta` that type stripping keeps;
/// - in an ES module, a name exported twice (two `export default`
///   included; an `export { x }` of a name the stripped module does not
///   declare is one of `node_load_errors`' refusals);
/// - anywhere in the file, what depends on strict mode code
///   (`early::walk_program`): reserved words, `eval` and `arguments` bound,
///   referenced, assigned or used as labels, legacy octal literals and
///   escapes, `delete` of a name, repeated parameters, HTML-like comments in
///   a module, `with`, and class names. Names bound by TypeScript-only
///   declarations (`declare const eval: any`, an overload `function
///   yield(): void`, `import { type x as eval }`, `import type eval =
///   require(..)`, the parameters of a function type) count where type
///   stripping's parser checks them: in a file with an `import` or `export`
///   statement, under a `"use strict"` that is the first statement, and in a
///   class. The names of type aliases, interfaces, type parameters, enums
///   and `declare namespace`s are not checked there, as in Node.
///
/// The names that native functions bind and reference, and their parameter
/// lists, are checked when they are lowered, function by function.
///
/// A file whose package config Node refuses (`Loading::package_error`) has
/// only that error: Node does not parse it.
fn module_early_errors(ret: &oxc_parser::ParserReturn, loading: &Loading) -> Vec<Diagnostic> {
    early_errors_and_refusals(ret, loading).0
}

/// Every reason Node gives for not loading the file parsed as `ret`, other
/// than its extension (`unstripped_extension`): the early errors
/// (`module_early_errors`), and the TypeScript that type stripping refuses
/// (`early::Found::refusals`): an enum, a namespace that holds values, the
/// `module` keyword, `import x = ..` and `export = ..`, a parameter
/// property, an angle-bracket type assertion, and what V8 cannot run after
/// stripping (decorators, `accessor` fields, `export { T }` of a type in an
/// ES module). `zoni analyze` reports only the early errors: it scores
/// TypeScript that projects usually compile with `tsc`, which supports
/// all of these.
fn node_load_errors(ret: &oxc_parser::ParserReturn, loading: &Loading) -> Vec<Diagnostic> {
    let (mut early, refusals) = early_errors_and_refusals(ret, loading);
    if loading.package_error.is_none() {
        early.extend(refusals);
        early.sort_by_key(|d| (d.span.lo, d.span.hi));
    }
    early
}

/// Node 26 strips types only from `.ts`, `.mts` and `.cts` files (with
/// those lowercase extensions). It runs any other file, `.tsx`, `.TS` or a
/// `.js` file with types included, as JavaScript, where a type annotation
/// is a `SyntaxError`, so Zoni does not treat such a file as one Node runs.
fn unstripped_extension(name: &str) -> Option<Diagnostic> {
    let real = real_name(name);
    if [".ts", ".mts", ".cts"].iter().any(|e| real.ends_with(e)) {
        return None;
    }
    let ext = std::path::Path::new(&real).extension().map(|e| format!("a `.{}` file", e.to_string_lossy())).unwrap_or_else(|| "a file without an extension".into());
    let link = if std::path::Path::new(name).file_name() != std::path::Path::new(&real).file_name() {
        format!(" (`{name}` is a symbolic link to {real}, and Node goes by the real path)")
    } else {
        String::new()
    };
    Some(
        Diagnostic::error(codes::PARSE, Span::DUMMY, format!("Node does not strip types from {ext}{link}: it runs it as JavaScript, so this is not a file Zoni can compile for Node"))
            .with_note("Node 26 strips types only from files named `.ts`, `.mts` or `.cts` (lowercase); rename the file"),
    )
}

/// The top-level checks of `module_early_errors`, the walk's early errors,
/// and the walk's refusals.
fn early_errors_and_refusals(ret: &oxc_parser::ParserReturn, loading: &Loading) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
    if let Some(e) = &loading.package_error {
        let d = Diagnostic::error(codes::PARSE, Span::DUMMY, format!("Node refuses to load this file: {e}"))
            .with_note("Node reads the nearest package.json to decide whether a `.ts` file is an ES module or CommonJS");
        return (vec![d], vec![]);
    }
    let program = &ret.program;
    let esm = loading.kind == ModuleKind::Esm;
    let mut out = vec![];
    if !esm {
        if let Some(span) = esm_syntax(ret) {
            out.push(early_error(span, "a CommonJS file (`.cts`, or `\"type\": \"commonjs\"` in package.json) cannot use `import`, `export` or `import.meta`".into()));
        }
    }
    let mut lexical: Vec<(String, oxc_span::Span)> = vec![];
    let mut vars: Vec<(String, oxc_span::Span)> = vec![];
    // Function declarations with a body.
    let mut functions: Vec<(String, oxc_span::Span)> = vec![];
    let function = |f: &ast::Function, functions: &mut Vec<(String, oxc_span::Span)>| {
        if let (Some(id), Some(_), false) = (&f.id, &f.body, f.declare) {
            functions.push((id.name.as_str().to_string(), id.span));
        }
    };
    let decl = |d: &ast::Declaration, lexical: &mut Vec<(String, oxc_span::Span)>, vars: &mut Vec<(String, oxc_span::Span)>, functions: &mut Vec<(String, oxc_span::Span)>| {
        use ast::Declaration as D;
        match d {
            D::VariableDeclaration(v) if !v.declare => {
                let to = if v.kind == ast::VariableDeclarationKind::Var { vars } else { lexical };
                for x in &v.declarations {
                    for id in x.id.get_binding_identifiers() {
                        to.push((id.name.as_str().to_string(), id.span));
                    }
                }
            }
            D::FunctionDeclaration(f) => function(f, functions),
            D::ClassDeclaration(c) if !c.declare => {
                if let Some(id) = &c.id {
                    lexical.push((id.name.as_str().to_string(), id.span));
                }
            }
            _ => {}
        }
    };
    for s in &program.body {
        match s {
            Statement::ImportDeclaration(i) if i.import_kind != ast::ImportOrExportKind::Type => {
                for spec in i.specifiers.iter().flatten() {
                    let type_only = matches!(spec, ast::ImportDeclarationSpecifier::ImportSpecifier(x) if x.import_kind == ast::ImportOrExportKind::Type);
                    if !type_only {
                        lexical.push((spec.local().name.as_str().to_string(), spec.local().span));
                    }
                }
            }
            Statement::ExportDeclaration(e) => decl(&e.declaration, &mut lexical, &mut vars, &mut functions),
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => function(f, &mut functions),
                ast::ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        lexical.push((id.name.as_str().to_string(), id.span));
                    }
                }
                _ => {}
            },
            other => match other.as_declaration() {
                Some(d) => decl(d, &mut lexical, &mut vars, &mut functions),
                None => var_names(other, &mut vars),
            },
        }
    }
    // A module's function declarations are lexical; CommonJS's, at the top
    // of the wrapper function's body, are `var`-like.
    if esm { lexical.extend(functions) } else { vars.extend(functions) }
    let mut seen: HashSet<&str> = HashSet::new();
    for (name, span) in &lexical {
        if !seen.insert(name) {
            out.push(early_error(*span, format!("`{name}` is declared twice at the top level")));
        } else if !esm && COMMONJS_WRAPPER.contains(&name.as_str()) {
            out.push(early_error(*span, format!("`{name}` is a parameter of the CommonJS module wrapper and cannot be declared with `let`, `const` or `class`")));
        }
    }
    let what = if esm { "`let`, `const`, `class`, function or import" } else { "`let`, `const` or `class`" };
    for (name, span) in &vars {
        if seen.contains(name.as_str()) {
            out.push(early_error(*span, format!("`{name}` is declared with {} and also as a {what}", if esm { "`var`" } else { "`var` or as a function" })));
        }
    }
    let mut undeclared_exports = vec![];
    if esm {
        let bound: HashSet<&str> = lexical.iter().chain(&vars).map(|(n, _)| n.as_str()).collect();
        let (dup, undeclared) = export_errors(program, &bound);
        out.extend(dup);
        undeclared_exports = undeclared;
    }
    let natives: HashSet<oxc_span::Span> = program
        .body
        .iter()
        .filter_map(|s| match s {
            Statement::FunctionDeclaration(f) => Some(f),
            Statement::ExportDeclaration(e) => match &e.declaration {
                ast::Declaration::FunctionDeclaration(f) => Some(f),
                _ => None,
            },
            _ => None,
        })
        .filter(|f| f.body.as_ref().is_some_and(|b| b.directives.iter().any(|d| d.directive.as_str() == "use native")))
        .map(|f| f.span)
        .collect();
    let mut found = early::walk_program(program, loading, &natives);
    out.extend(found.early);
    out.sort_by_key(|d| (d.span.lo, d.span.hi));
    found.refusals.extend(undeclared_exports);
    (out, found.refusals)
}

/// The name in an export list.
fn export_name(n: &ast::ModuleExportName) -> String {
    match n {
        ast::ModuleExportName::IdentifierName(i) => i.name.as_str().to_string(),
        ast::ModuleExportName::IdentifierReference(i) => i.name.as_str().to_string(),
        ast::ModuleExportName::StringLiteral(s) => s.value.display().to_string(),
    }
}

/// An ES module's export errors: a name exported twice, and (second)
/// `export { x }` where the stripped module declares no value `x` at the
/// top level (`bound`). Type-only exports (`export type`, `export { type T
/// }`, `export interface`, `export declare`, an overload signature) are
/// erased first. The second is a refusal (`node_load_errors`): `tsc`
/// removes `export { T }` of a type, type stripping cannot.
fn export_errors(program: &ast::Program, bound: &HashSet<&str>) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
    use ast::ImportOrExportKind::Type;
    let mut undeclared = vec![];
    let mut names: Vec<(String, oxc_span::Span)> = vec![];
    for s in &program.body {
        match s {
            Statement::ExportNamedDeclaration(e) if e.export_kind != Type => {
                for spec in e.specifiers.iter().filter(|x| x.export_kind != Type) {
                    let local = export_name(&spec.local);
                    if !bound.contains(local.as_str()) {
                        undeclared.push(early_error(
                            spec.local.span(),
                            format!("`export {{ {local} }}` names `{local}`, which this module does not declare as a value (type stripping erases types, interfaces, `declare` declarations and type-only imports; write `export type {{ {local} }}` for a type)"),
                        ));
                    }
                    names.push((export_name(&spec.exported), spec.exported.span()));
                }
            }
            Statement::ExportFromDeclaration(e) if e.export_kind != Type => {
                for spec in e.specifiers.iter().filter(|x| x.export_kind != Type) {
                    names.push((export_name(&spec.exported), spec.exported.span()));
                }
            }
            Statement::ExportAllDeclaration(e) if e.export_kind != Type => {
                if let Some(n) = &e.exported {
                    names.push((export_name(n), n.span()));
                }
            }
            Statement::ExportDeclaration(e) if !erased_declaration(&e.declaration) => {
                use ast::Declaration as D;
                match &e.declaration {
                    D::VariableDeclaration(v) => {
                        for id in v.declarations.iter().flat_map(|x| x.id.get_binding_identifiers()) {
                            names.push((id.name.as_str().to_string(), id.span));
                        }
                    }
                    D::FunctionDeclaration(f) => names.extend(f.id.iter().map(|id| (id.name.as_str().to_string(), id.span))),
                    D::ClassDeclaration(c) => names.extend(c.id.iter().map(|id| (id.name.as_str().to_string(), id.span))),
                    D::TSEnumDeclaration(x) => names.push((x.id.name.as_str().to_string(), x.id.span)),
                    D::TSNamespaceDeclaration(x) => names.push((x.id.name.as_str().to_string(), x.id.span)),
                    _ => {}
                }
            }
            Statement::ExportDefaultDeclaration(e) if !erased_statement(s) => names.push(("default".into(), e.span)),
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    let mut dup = vec![];
    for (name, span) in names {
        if !seen.insert(name.clone()) {
            dup.push(early_error(span, format!("`{name}` is exported twice")));
        }
    }
    (dup, undeclared)
}

/// The value names `program` binds at the top level: declarations,
/// including exported ones, and imports. Ambient (`declare`) declarations
/// bind nothing at run time.
fn module_value_names(program: &ast::Program) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut add = |id: &ast::BindingIdentifier| {
        out.insert(id.name.as_str().to_string());
    };
    for s in &program.body {
        let decl = match s {
            Statement::ImportDeclaration(i) => {
                for spec in i.specifiers.iter().flatten() {
                    add(spec.local());
                }
                None
            }
            Statement::ExportDeclaration(e) => Some(&e.declaration),
            Statement::ExportDefaultDeclaration(e) => {
                match &e.declaration {
                    ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.id.iter().for_each(&mut add),
                    ast::ExportDefaultDeclarationKind::ClassDeclaration(c) => c.id.iter().for_each(&mut add),
                    _ => {}
                }
                None
            }
            other => other.as_declaration(),
        };
        use ast::Declaration as D;
        match decl {
            Some(D::VariableDeclaration(v)) if !v.declare => v.declarations.iter().for_each(|d| d.id.get_binding_identifiers().iter().for_each(|id| add(id))),
            Some(D::FunctionDeclaration(f)) if !f.declare => f.id.iter().for_each(&mut add),
            Some(D::ClassDeclaration(c)) if !c.declare => c.id.iter().for_each(&mut add),
            Some(D::TSEnumDeclaration(e)) if !e.declare => add(&e.id),
            Some(D::TSNamespaceDeclaration(n)) if !n.declare => add(&n.id),
            Some(D::TSImportEqualsDeclaration(i)) => add(&i.id),
            _ => {}
        }
    }
    out
}

/// A number or boolean literal, possibly negated, parenthesized or under a
/// type assertion.
fn literal_value(e: &Expression) -> Option<ConstValue> {
    match e.without_parentheses() {
        Expression::NumericLiteral(n) => Some(ConstValue::Number(n.value)),
        Expression::BooleanLiteral(b) => Some(ConstValue::Boolean(b.value)),
        Expression::UnaryExpression(u) => match (u.operator, literal_value(&u.argument)?) {
            (ast::UnaryOperator::UnaryNegation, ConstValue::Number(v)) => Some(ConstValue::Number(-v)),
            (ast::UnaryOperator::UnaryPlus, ConstValue::Number(v)) => Some(ConstValue::Number(v)),
            _ => None,
        },
        Expression::TSAsExpression(a) => literal_value(&a.expression),
        Expression::TSSatisfiesExpression(a) => literal_value(&a.expression),
        _ => None,
    }
}

/// A declarator whose evaluation runs no code: it binds a name (a
/// destructuring pattern can run defaults) to nothing or to an inert value.
fn inert_declarator(v: &ast::VariableDeclarator) -> bool {
    matches!(v.id, ast::BindingPattern::BindingIdentifier(_)) && v.init.as_ref().is_none_or(inert)
}

/// An expression whose evaluation runs no code: a literal or a function value.
fn inert(e: &Expression) -> bool {
    match e.without_parentheses() {
        Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        Expression::UnaryExpression(u) => {
            matches!(u.operator, ast::UnaryOperator::UnaryNegation | ast::UnaryOperator::UnaryPlus)
                && matches!(u.argument.without_parentheses(), Expression::NumericLiteral(_))
        }
        Expression::TSAsExpression(a) => inert(&a.expression),
        Expression::TSSatisfiesExpression(a) => inert(&a.expression),
        _ => false,
    }
}

/// A top-level statement whose evaluation runs no code: it only declares
/// functions and types, imports, or binds literals and function values.
fn declares_only(s: &Statement) -> bool {
    fn declaration(d: &ast::Declaration) -> bool {
        use ast::Declaration as D;
        match d {
            D::FunctionDeclaration(_) | D::TSTypeAliasDeclaration(_) | D::TSInterfaceDeclaration(_) => true,
            D::VariableDeclaration(v) => v.declare || v.declarations.iter().all(inert_declarator),
            D::TSEnumDeclaration(e) => e.declare,
            D::TSNamespaceDeclaration(n) => n.declare,
            D::TSExternalModuleDeclaration(m) => m.declare,
            D::TSGlobalDeclaration(g) => g.declare,
            _ => false,
        }
    }
    match s {
        Statement::EmptyStatement(_)
        | Statement::ImportDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::ExportAllDeclaration(_) => true,
        Statement::ExportDeclaration(e) => declaration(&e.declaration),
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ast::ExportDefaultDeclarationKind::FunctionDeclaration(_) | ast::ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => true,
            ast::ExportDefaultDeclarationKind::ClassDeclaration(_) => false,
            other => other.as_expression().is_some_and(inert),
        },
        other => other.as_declaration().is_some_and(declaration),
    }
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
    /// The statement being lowered has called a native function so far. The
    /// call may write to a byte array, so nothing may be hoisted before it.
    called: bool,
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
    /// `"invariant .."` and `"decreases .."` directives already read by
    /// their loop.
    invariants_seen: HashSet<u32>,
    /// A loop in the body states a `"decreases .."` measure.
    decreases_stated: bool,
    /// Analysis: the return type could not be read, so `return` values are
    /// checked for blockers but not converted.
    ret_unknown: bool,
    /// While inferring the return type: the type of each `return`'s value
    /// (`undefined` for `return;`), or `None` where the value was rejected.
    returns: Option<Vec<Option<TsTy>>>,
    /// The function's top-level statement, and whether it is hoisted
    /// (`FnLike::order`, `FnLike::hoisted`).
    order: usize,
    hoisted: bool,
    /// Names in the function are restricted as in strict mode code
    /// (`Lowerer::names_strict`).
    strict: bool,
    /// The file is parsed with the module goal (`Lowerer::module`).
    module: bool,
    /// `await` cannot be a name in the function (`Lowerer::await_reserved`).
    await_reserved: bool,
    /// The file is an ES module (`Lowerer::esm`).
    esm: bool,
}

/// A `number | undefined` binding narrowed to `number` by a test such as
/// `x !== undefined`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Narrow {
    Var(VarId),
    Result,
}

type TExpr = (Expr, TsTy);

/// The outcome of inferring a function's return type.
enum Inferred {
    Type(TsTy),
    /// Analysis: some returned values were rejected, so the type is not
    /// known, but the values that were seen have one.
    Unknown,
    /// It calls a function whose return type is not inferred yet.
    Waiting,
    /// Its values have no common type in the subset (the distinct types).
    Outside(Vec<TsTy>),
    /// The body has errors, which were reported.
    Failed,
}

/// The return type of a function that returns values of the types `all`
/// (`undefined` for `return;` and for reaching the end), if the subset has
/// one: `void`, `boolean`, `number` or `number | undefined`. This is the
/// annotation the function is then lowered with, so every value is checked
/// against it as usual.
fn join_returns(all: &[TsTy]) -> Option<TsTy> {
    use TsTy::*;
    if all.iter().all(|t| matches!(t, Undefined | Void)) {
        Some(Void)
    } else if all.iter().all(|t| *t == Boolean) {
        Some(Boolean)
    } else if all.iter().all(|t| *t == Number) {
        Some(Number)
    } else if all.iter().all(|t| matches!(t, Number | NumberOrUndefined | ByteOrUndefined | Undefined)) {
        Some(NumberOrUndefined)
    } else {
        None
    }
}

fn has_defaults(f: &FnLike) -> bool {
    f.params.items.iter().any(|p| p.initializer.is_some())
}

/// The function states a clause over its arguments: `requires`, `ensures`
/// or `decreases`, read as `contract` reads them (the first word).
fn has_clauses(f: &FnLike) -> bool {
    f.directives().iter().any(|d| matches!(d.directive.as_str().split_whitespace().next(), Some("requires" | "ensures" | "decreases")))
}

/// A fresh context for the body of `f`, with its parameters bound
/// (analysis: a rejected parameter is poisoned, so its uses are not
/// reported again). `ret` is `None` when the return type is unknown.
/// Where a reserved name cannot be declared, for the message.
fn reserved_where(esm: bool, module_goal: bool, strict: bool) -> &'static str {
    if esm {
        "in a module"
    } else if module_goal {
        "in a file with an `import` or `export` statement (Node's type stripping parses it as a module)"
    } else if strict {
        "in strict mode code"
    } else {
        "with `let`, `const` or `class`"
    }
}

fn new_cx(lw: &Lowerer, f: &FnLike, param_tys: &[Option<TsTy>], ret: Option<TsTy>) -> (FnCx, Vec<VarId>) {
    let mut cx = FnCx {
        name: f.name.clone(),
        locals: vec![],
        scopes: vec![Scope::default()],
        ret: ret.unwrap_or(TsTy::Void),
        pre: vec![],
        called: false,
        conditional_depth: 0,
        loop_depth: 0,
        result_ty: None,
        narrowed: vec![],
        narrowed_after: vec![],
        invariants_seen: HashSet::new(),
        decreases_stated: false,
        ret_unknown: ret.is_none(),
        returns: None,
        order: f.order,
        hoisted: f.hoisted,
        strict: lw.names_strict(f),
        module: lw.module,
        await_reserved: lw.await_reserved(f.span),
        esm: lw.esm,
    };
    let mut params = vec![];
    // With a default parameter, the parameters are bound one at a time by
    // `bind_params`, after each default is evaluated, and until then they
    // are in their temporal dead zone.
    let defaults = f.params.items.iter().any(|p| p.initializer.is_some());
    for (p, t) in f.params.items.iter().zip(param_tys) {
        match (&p.pattern, t) {
            (ast::BindingPattern::BindingIdentifier(id), Some(t)) if defaults => {
                let v = cx.locals.len() as VarId;
                let name = if p.initializer.is_some() { format!("{}$arg", id.name.as_str()) } else { id.name.as_str().to_string() };
                cx.locals.push(Local { name, ty: t.core(), mutable: p.initializer.is_none(), span: sp(id.span) });
                cx.scopes[0].pending.insert(id.name.as_str().to_string());
                params.push(v);
            }
            (ast::BindingPattern::BindingIdentifier(id), Some(t)) => {
                let v = new_local(&mut cx, id.name.as_str(), *t, true, sp(id.span));
                params.push(v);
            }
            (pat, _) => {
                for id in pat.get_binding_identifiers() {
                    cx.scopes[0].poisoned.insert(id.name.as_str().to_string());
                }
            }
        }
    }
    if let Some(rest) = &f.params.rest {
        for id in rest.rest.argument.get_binding_identifiers() {
            cx.scopes[0].poisoned.insert(id.name.as_str().to_string());
        }
    }
    (cx, params)
}

impl<'s> Lowerer<'s> {
    fn new(file: &'s SourceFile, diags: Vec<Diagnostic>) -> Self {
        Lowerer {
            file,
            diags,
            sigs: HashMap::new(),
            non_native: HashSet::new(),
            collect: false,
            partial: HashMap::new(),
            calls: vec![],
            keys: HashMap::new(),
            type_params: HashSet::new(),
            type_decls: HashMap::new(),
            contextual: false,
            hidden: 0,
            pending: HashMap::new(),
            blocked_on_pending: false,
            consts: HashMap::new(),
            module_names: HashSet::new(),
            module: true,
            await_from: 0,
            strict_file: true,
            swc_strict_file: true,
            esm: true,
        }
    }

    fn set_loading(&mut self, program: &ast::Program, loading: &Loading) {
        self.esm = loading.kind == ModuleKind::Esm;
        self.module = loading.module_goal;
        self.await_from = loading.await_from;
        self.strict_file = self.esm || has_use_strict(&program.directives, &program.body);
        self.swc_strict_file = early::swc_use_strict(program.source_text, &program.directives, &program.body);
    }

    /// Whether `f`'s code is strict mode code: the whole file is, `f` is a
    /// class method, or it has a `"use strict"` directive.
    fn fn_strict(&self, f: &FnLike) -> bool {
        self.strict_file || f.method || f.use_strict()
    }

    /// Whether names in `f` are restricted as in strict mode code: V8 runs
    /// it as strict mode code (`fn_strict`), or type stripping's parser
    /// reads it so (a first statement that starts with `"use strict"`, in
    /// the file or in `f`'s body; the module goal is `module`).
    /// `await` cannot be a name in a top-level function at `span`
    /// (`Loading::await_from`).
    fn await_reserved(&self, span: oxc_span::Span) -> bool {
        self.esm || span.start >= self.await_from
    }

    fn names_strict(&self, f: &FnLike) -> bool {
        self.fn_strict(f)
            || self.swc_strict_file
            || matches!(f.body, Some(FnBody::Block(b)) if early::swc_use_strict(&self.file.text, &b.directives, &b.statements))
    }

    /// Attach an analysis reason and detail to the last diagnostic.
    fn key(&mut self, reason: impl Into<String>, detail: impl Into<String>) -> Option<()> {
        if let Some(i) = self.diags.len().checked_sub(1) {
            self.keys.insert(i, (reason.into(), detail.into()));
        }
        None
    }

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
                    // The type argument names the kind of buffer behind the
                    // view, which changes nothing about reading it.
                    if id.name.as_str() == "Uint8Array" && r.type_arguments.as_ref().is_none_or(|a| buffer_type_argument(&a.params)) {
                        return Some(TsTy::Bytes);
                    }
                }
                self.unsupported(r.span, &format!("the type `{}`", self.file.snippet(sp(r.span))));
                let (reason, detail) = analyze::type_key(self, t);
                self.key(reason, detail)?;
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
                            self.unsupported(m.span(), &format!("the type `{}` in a union", self.file.snippet(sp(m.span()))));
                            let (reason, detail) = analyze::union_key(self, u);
                            self.key(reason, detail)?;
                        }
                    }
                }
                if has_num && has_undef {
                    Some(TsTy::NumberOrUndefined)
                } else {
                    self.unsupported(u.span, "this union type");
                    let (reason, detail) = analyze::union_key(self, u);
                    self.key(reason, detail)?;
                    None
                }
            }
            other => {
                self.unsupported(other.span(), &format!("the type `{}`", self.file.snippet(sp(other.span()))));
                let (reason, detail) = analyze::type_key(self, other);
                self.key(reason, detail)?;
                None
            }
        }
    }

    fn signature(&mut self, f: &FnLike, id: FnId) -> Option<Sig> {
        let name = if f.name.is_empty() { "<anonymous>" } else { f.name.as_str() };
        // Outside analysis, the first problem rejects the signature. In
        // analysis every part is checked, and what could be read is kept.
        let mut ok = true;
        macro_rules! fail {
            () => {{
                if !self.collect {
                    return None;
                }
                ok = false;
            }};
        }
        if f.is_generator || f.is_async {
            self.unsupported(f.span, "an async or generator function");
            self.key(if f.is_async { "an async function" } else { "a generator function" }, "");
            fail!();
        }
        if f.type_parameters.is_some() {
            self.unsupported(f.span, "a generic function");
            fail!();
        }
        if f.params.rest.is_some() {
            self.unsupported(f.params.span, "a rest parameter");
            fail!();
        }
        let mut params = vec![];
        let mut required = 0;
        // Reserved parameter names are early errors in strict mode code
        // (an ES module, a class body, or under `"use strict"`). So are
        // duplicate parameter names there, and also in sloppy mode code
        // for an arrow function, a method, or a parameter list that is not
        // simple (with a default, a destructuring or a rest parameter).
        // Optional parameters (`x?: T`) are simple once types are stripped.
        let strict = self.fn_strict(f);
        let simple = f.params.rest.is_none() && f.params.items.iter().all(|p| p.initializer.is_none() && matches!(p.pattern, ast::BindingPattern::BindingIdentifier(_)));
        if !simple && f.use_strict() {
            self.diags.push(early_error(f.span, "a function with a default, destructuring or rest parameter cannot have a `\"use strict\"` directive".into()));
            self.key("a JavaScript early error (`SyntaxError`)", "");
            fail!();
        }
        let unique = strict || !simple || f.arrow || f.method;
        let mut names: HashSet<String> = HashSet::new();
        let rest_ids = f.params.rest.iter().flat_map(|r| r.rest.argument.get_binding_identifiers());
        for id in f.params.items.iter().flat_map(|p| p.pattern.get_binding_identifiers()).chain(rest_ids) {
            let n = id.name.as_str();
            let problem = if !names.insert(n.to_string()) && unique {
                Some(format!("the parameter `{n}` is declared twice"))
            } else if reserved_binding(n, self.names_strict(f), self.module, self.await_reserved(f.span)) {
                Some(format!("a parameter cannot be named `{n}`"))
            } else {
                None
            };
            if let Some(m) = problem {
                self.diags.push(early_error(id.span, m));
                self.key("a JavaScript early error (`SyntaxError`)", "");
                fail!();
            }
        }
        for (i, p) in f.params.items.iter().enumerate() {
            let mut this_ok = true;
            // `x?: number` and `x = d` (`x: number = d`) take `undefined`
            // when the argument is missing. A default replaces `undefined`,
            // including an `undefined` passed explicitly.
            let has_default = p.initializer.is_some();
            let optional = p.optional || has_default;
            if !optional {
                required = i + 1;
            }
            if !matches!(p.pattern, ast::BindingPattern::BindingIdentifier(_)) {
                self.unsupported(p.span, "a destructuring parameter");
                fail!();
                this_ok = false;
            }
            let Some(ann) = &p.type_annotation else {
                // A default parameter takes its type from the default, which
                // is checked with the body.
                if has_default {
                    params.push(this_ok.then_some(TsTy::NumberOrUndefined));
                    continue;
                }
                self.err(codes::MISSING_TYPE, p.span, format!("parameter of `{name}` needs a type annotation"));
                if self.contextual {
                    self.key("a function typed by its variable (`const f: T = (x) => …`)", "");
                }
                fail!();
                params.push(None);
                continue;
            };
            match self.parse_type(&ann.type_annotation, false) {
                Some(TsTy::Number | TsTy::NumberOrUndefined) if optional => params.push(this_ok.then_some(TsTy::NumberOrUndefined)),
                Some(t) if optional => {
                    let what = if has_default { "a default parameter" } else { "an optional parameter" };
                    self.unsupported(p.span, &format!("{what} of type `{}`", t.describe()));
                    self.key(format!("{what} that is not a `number`"), t.describe());
                    fail!();
                    params.push(None);
                }
                Some(t) => params.push(this_ok.then_some(t)),
                None => {
                    fail!();
                    params.push(None);
                }
            }
        }
        let ret = match &f.return_type {
            Some(r) => match self.parse_type(&r.type_annotation, true) {
                Some(t) => Some(t),
                None => {
                    fail!();
                    None
                }
            },
            // Inferred from the body once every annotated signature is
            // known (`infer_returns`). An async function or generator
            // returns an object, which nothing in the subset describes.
            None => None,
        };
        let infer = f.return_type.is_none() && !f.is_async && !f.is_generator;
        if !ok {
            self.partial.insert(f.name.clone(), PartialSig { params, ret });
            if infer {
                self.pending.insert(f.name.clone(), None);
            }
            return None;
        }
        let params = params.into_iter().map(|p| p.unwrap()).collect();
        match ret {
            Some(ret) => Some(Sig { id, params, ret, required }),
            None => {
                if self.sigs.contains_key(&f.name) || self.pending.contains_key(&f.name) {
                    self.err(codes::DUPLICATE, f.span, format!("`{name}` is declared twice"));
                }
                self.pending.insert(f.name.clone(), Some(Sig { id, params, ret: TsTy::Void, required }));
                None
            }
        }
    }

    /// Infer the return types of the functions in `fns` that have no
    /// return type annotation (those in `pending`), then treat each as if it
    /// had been annotated with the inferred type. A function whose return
    /// type depends on another one's waits for it, so the order does not
    /// matter. Recursion through unannotated functions is rejected, as in
    /// TypeScript. `setup` prepares the lowerer for the `i`th function
    /// (analysis: its type parameters). Returns, per function, the
    /// diagnostics this added and the number of `return` values that could
    /// not be checked (analysis: the return type is then unknown).
    fn infer_returns(&mut self, fns: &[&FnLike], mut setup: impl FnMut(&mut Self, usize)) -> Vec<(std::ops::Range<usize>, usize)> {
        let mut out = vec![(0..0, 0); fns.len()];
        let mut todo: Vec<usize> = (0..fns.len()).filter(|&i| self.pending.contains_key(&fns[i].name)).collect();
        loop {
            let mut waiting = vec![];
            let before = todo.len();
            for i in todo {
                setup(self, i);
                let f = fns[i];
                let start = self.diags.len();
                let mut unknown = 0;
                match self.infer_return(f) {
                    Inferred::Waiting => {
                        waiting.push(i);
                        continue;
                    }
                    Inferred::Type(t) => self.resolve_return(&f.name, Some(t)),
                    Inferred::Unknown => {
                        unknown = 1;
                        self.resolve_return(&f.name, None);
                    }
                    Inferred::Failed => self.resolve_return(&f.name, None),
                    Inferred::Outside(seen) => {
                        let list: Vec<&str> = seen.iter().map(|t| t.describe()).collect();
                        let mut d = Diagnostic::error(
                            codes::MISSING_TYPE,
                            sp(f.span),
                            format!("`{}` needs a return type annotation: it returns {}, and no type in the native subset covers them", f.name, list.join(" and ")),
                        );
                        if seen.contains(&TsTy::Undefined) {
                            d = d.with_note("`return;` and reaching the end of the function return `undefined`");
                        }
                        self.diags.push(d);
                        self.key("a return type that cannot be inferred within the subset", list.join(" | "));
                        self.resolve_return(&f.name, None);
                    }
                }
                out[i] = (start..self.diags.len(), unknown);
            }
            todo = waiting;
            if todo.is_empty() || todo.len() == before {
                break;
            }
        }
        // What is left waits on itself, through calls.
        for i in todo {
            setup(self, i);
            let f = fns[i];
            let start = self.diags.len();
            self.diags.push(
                Diagnostic::error(
                    codes::MISSING_TYPE,
                    sp(f.span),
                    format!("`{}` needs a return type annotation: its return type depends on itself through calls", f.name),
                )
                .with_note("TypeScript cannot infer it either"),
            );
            self.key("a recursive function without a return type annotation", "");
            self.resolve_return(&f.name, None);
            out[i] = (start..self.diags.len(), 0);
        }
        out
    }

    /// Record the return type inferred for `name`, or that there is none:
    /// the function then is rejected (analysis: its body is still checked).
    fn resolve_return(&mut self, name: &str, ret: Option<TsTy>) {
        let Some(sig) = self.pending.remove(name) else { return };
        match (sig, ret) {
            (Some(mut sig), Some(t)) => {
                sig.ret = t;
                self.sigs.insert(name.to_string(), sig);
            }
            (Some(sig), None) => {
                if self.collect {
                    let params = sig.params.into_iter().map(Some).collect();
                    self.partial.insert(name.to_string(), PartialSig { params, ret: None });
                }
            }
            (None, t) => {
                if let Some(p) = self.partial.get_mut(name) {
                    p.ret = t;
                }
            }
        }
    }

    /// Lower the body of `f` once, without a return type, to see the type
    /// of each value it returns and whether it can reach its end. Nothing
    /// it produces is kept, except its errors outside analysis.
    fn infer_return(&mut self, f: &FnLike) -> Inferred {
        let param_tys: Vec<Option<TsTy>> = match self.pending.get(&f.name) {
            Some(Some(sig)) => sig.params.iter().map(|t| Some(*t)).collect(),
            _ => match self.partial.get(&f.name) {
                Some(p) => p.params.clone(),
                None => return Inferred::Failed,
            },
        };
        let Some(body) = f.body else { return Inferred::Failed };
        let (mut cx, params) = new_cx(self, f, &param_tys, None);
        cx.ret_unknown = false;
        cx.returns = Some(vec![]);
        let (diags, calls, hidden) = (self.diags.len(), self.calls.len(), self.hidden);
        self.blocked_on_pending = false;
        let prologue = self.bind_params(&mut cx, f, &param_tys, &params);
        let stmts = match body {
            FnBody::Block(b) => self.block(&mut cx, &b.statements),
            FnBody::Expr(e) => self.ret_stmt(&mut cx, Some(e), e.span()),
        };
        let stmts = prologue.and(stmts);
        cx.pre.clear();
        let errors = self.diags[diags..].iter().any(|d| d.is_error());
        let waiting = std::mem::take(&mut self.blocked_on_pending);
        self.calls.truncate(calls);
        self.hidden = hidden;
        if waiting || self.collect || !errors {
            self.diags.truncate(diags);
            self.keys.retain(|i, _| *i < diags);
        }
        if waiting {
            return Inferred::Waiting;
        }
        if errors && !self.collect {
            // The body's own errors reject the function.
            return Inferred::Failed;
        }
        let seen = cx.returns.take().unwrap_or_default();
        let complete = !errors && stmts.is_some() && seen.iter().all(Option::is_some);
        let mut all: Vec<TsTy> = seen.into_iter().flatten().collect();
        if let Some(s) = &stmts {
            if !zoni_core::check::block_diverges(s) {
                all.push(TsTy::Undefined);
            }
        }
        match join_returns(&all) {
            Some(t) if complete => Inferred::Type(t),
            Some(_) if self.collect => Inferred::Unknown,
            Some(_) => {
                self.err(codes::MISSING_TYPE, f.span, format!("`{}` needs a return type annotation", f.name));
                Inferred::Failed
            }
            None => {
                let mut distinct: Vec<TsTy> = vec![];
                for t in all {
                    let t = if t == TsTy::ByteOrUndefined { TsTy::NumberOrUndefined } else { t };
                    if !distinct.contains(&t) {
                        distinct.push(t);
                    }
                }
                Inferred::Outside(distinct)
            }
        }
    }

    /// Bind the parameters of a function with a default parameter, left to
    /// right. A default is evaluated only when its argument is `undefined`,
    /// with the earlier parameters in scope; it cannot see the later ones
    /// (their temporal dead zone). `param_tys` are the parameters' types
    /// (`None`: rejected, in analysis) and `params` the Core parameters
    /// that `new_cx` made for the accepted ones.
    fn bind_params(&mut self, cx: &mut FnCx, f: &FnLike, param_tys: &[Option<TsTy>], params: &[VarId]) -> Option<Block> {
        if !has_defaults(f) {
            return Some(vec![]);
        }
        let mut out = vec![];
        let mut ok = true;
        let mut vars = params.iter().copied();
        for (p, t) in f.params.items.iter().zip(param_tys) {
            let (ast::BindingPattern::BindingIdentifier(id), Some(t)) = (&p.pattern, t) else { continue };
            let Some(var) = vars.next() else { break };
            let name = id.name.as_str();
            let span = sp(id.span);
            let Some(init) = &p.initializer else {
                cx.scopes[0].pending.remove(name);
                cx.scopes[0].names.insert(name.to_string(), Binding { var, ty: *t, mutable: true });
                continue;
            };
            // `x = d` is `x = arg === undefined ? d : arg`. Its own name is
            // still in its temporal dead zone while `d` runs.
            cx.conditional_depth += 1;
            let d = self.expr(cx, init);
            cx.conditional_depth -= 1;
            out.append(&mut cx.pre);
            cx.scopes[0].pending.remove(name);
            let d = match d {
                Some((e, TsTy::Number)) => Some(e),
                Some((_, other)) => {
                    self.unsupported(init.span(), &format!("a default value of type {}", other.describe()));
                    self.key("a default parameter that is not a `number`", other.describe());
                    None
                }
                None => None,
            };
            let Some(d) = d else {
                ok = false;
                cx.scopes[0].poisoned.insert(name.to_string());
                continue;
            };
            let arg = Expr::var(var, Ty::option(Ty::F64), span);
            let is_some = Expr::intrinsic(Intrinsic::IsSome, vec![arg.clone()], Ty::Bool, span);
            let unwrap = Expr::intrinsic(Intrinsic::Unwrap, vec![arg], Ty::F64, span);
            let value = Expr::new(ExprKind::Cond(Box::new(is_some), Box::new(unwrap), Box::new(d)), Ty::F64, span);
            let x = new_local(cx, name, TsTy::Number, true, span);
            out.push(Stmt { kind: StmtKind::Let { var: x, init: value }, span });
        }
        ok.then_some(out)
    }

    fn function(&mut self, f: &FnLike) -> Option<Function> {
        let name = f.name.clone();
        let (param_tys, ret): (Vec<Option<TsTy>>, Option<TsTy>) = match self.sigs.get(&name) {
            Some(sig) => (sig.params.iter().map(|t| Some(*t)).collect(), Some(sig.ret)),
            None if self.collect => {
                let p = self.partial.get(&name)?;
                (p.params.clone(), p.ret)
            }
            None => return None,
        };
        let (mut cx, params) = new_cx(self, f, &param_tys, ret);
        let body = f.body?;
        let sig_ret = cx.ret;
        let contract = if has_defaults(f) && has_clauses(f) {
            // Clauses speak of the arguments on entry, before defaults apply.
            self.unsupported(f.span, "a `requires`, `ensures` or `decreases` clause on a function with a default parameter");
            None
        } else {
            self.contract(&mut cx, f.directives(), &params, sig_ret)
        };
        if contract.is_none() && !self.collect {
            return None;
        }
        let prologue = self.bind_params(&mut cx, f, &param_tys, &params);
        if prologue.is_none() && !self.collect {
            return None;
        }
        let (stmts, end) = match body {
            FnBody::Block(b) => (self.block(&mut cx, &b.statements), Span::new(b.span.end.saturating_sub(1), b.span.end)),
            FnBody::Expr(e) => {
                let r = self.ret_stmt(&mut cx, Some(e), e.span());
                let mut out = std::mem::take(&mut cx.pre);
                let r = r.map(|r| {
                    out.extend(r);
                    out
                });
                (r, sp(e.span()))
            }
        };
        let mut contract = contract?;
        contract.decreases_stated |= cx.decreases_stated;
        let mut stmts = prologue?.into_iter().chain(stmts?).collect::<Vec<_>>();
        if cx.ret_unknown {
            return None;
        }
        // Falling off the end returns `undefined`.
        if !zoni_core::check::block_diverges(&stmts) {
            match sig_ret {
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
                            sig_ret.describe()
                        )),
                    );
                    return None;
                }
            }
        }
        if param_tys.iter().any(|t| t.is_none()) {
            return None;
        }
        Some(Function {
            name,
            modes: vec![ParamMode::Value; params.len()],
            params,
            ret: sig_ret.core(),
            locals: cx.locals,
            body: stmts,
            contract,
            origin: Origin::TypeScript,
            exported: f.exported,
            span: sp(f.span),
        })
    }

    /// Read the contract directives that follow `"use native"`:
    /// `"allocations N"`, `"effects { alloc, panic }"`, `"panics never"`,
    /// `"requires <expr>"`, `"ensures <expr>"` and `"decreases <expr>, .."`.
    /// Contract expressions are TypeScript expressions over the parameters
    /// (their values on entry) and, in `ensures`, `result`.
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
            // Without a clause (`"requires"` alone), `rest` is the empty end
            // of the directive, so its offset is still in the file.
            let (word, rest) = text_trim.split_once(char::is_whitespace).unwrap_or((text_trim, &text_trim[text_trim.len()..]));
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
                            m if m.starts_with("mutate(") && m.ends_with(')') => {
                                let name = m["mutate(".len()..m.len() - 1].trim();
                                let bytes = Ty::slice(Ty::Int(IntTy::U8));
                                match params.iter().position(|&p| cx.locals[p as usize].name == name && cx.locals[p as usize].ty == bytes) {
                                    Some(i) => effs.push(Effect::Mutate(i as u32)),
                                    None => {
                                        self.err(codes::CONTRACT, d.span, format!("`mutate({name})` does not name a `Uint8Array` parameter"));
                                        ok = false;
                                    }
                                }
                            }
                            other => {
                                self.err(codes::CONTRACT, d.span, format!("unknown effect `{other}` (known: alloc, panic, mutate(<parameter>))"));
                                ok = false;
                            }
                        }
                    }
                    c.effects = Some(effs);
                }
                "decreases" => {
                    if c.decreases_stated {
                        self.err(codes::CONTRACT, d.span, "a function states at most one `decreases` measure (list its clauses in one: \"decreases a, b\")");
                        ok = false;
                        continue;
                    }
                    c.decreases_stated = true;
                    match self.measure_clauses(cx, rest, rest_offset, d.span) {
                        Some(m) => c.decreases = m,
                        None => ok = false,
                    }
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
                            .with_note("contract directives: allocations N, effects { .. }, panics never, requires <expr>, ensures <expr>, decreases <expr>, .."),
                    );
                }
            }
        }
        ok.then_some(c)
    }

    // ---- statements -------------------------------------------------------

    fn block(&mut self, cx: &mut FnCx, stmts: &[Statement]) -> Option<Block> {
        let mut scope = Scope::default();
        // The function body itself: a `let` or `const` there may not reuse
        // a parameter's name (a SyntaxError in JavaScript).
        let body = cx.scopes.len() == 1;
        let mut redeclared = false;
        // `var` may repeat a `var` or a parameter (it is rejected as
        // unsupported), but not a `let` or `const` of the same block.
        let mut lexical: HashSet<String> = HashSet::new();
        let mut vars: HashSet<String> = HashSet::new();
        for s in stmts {
            if let Statement::VariableDeclaration(d) = s {
                let var = d.kind == ast::VariableDeclarationKind::Var;
                for decl in &d.declarations {
                    for name in self.declared_names(&decl.id) {
                        let reserved = if var { reserved_binding(&name, cx.strict, cx.module, cx.await_reserved) } else { reserved_lexical(&name, cx.strict, cx.module, cx.await_reserved) };
                        let twice = lexical.contains(&name) || (!var && vars.contains(&name));
                        if twice || reserved {
                            let m = if reserved {
                                format!("`{name}` cannot be declared {}", reserved_where(cx.esm, cx.module, cx.strict))
                            } else {
                                format!("`{name}` is declared twice in this block")
                            };
                            self.diags.push(early_error(decl.span, m));
                            self.key("a JavaScript early error (`SyntaxError`)", "");
                            redeclared = true;
                        }
                        if var {
                            vars.insert(name.clone());
                        } else {
                            lexical.insert(name.clone());
                        }
                        let params = &cx.scopes[0];
                        if !var && body && (params.names.contains_key(&name) || params.pending.contains(&name) || params.poisoned.contains(&name)) {
                            self.err(codes::PARSE, decl.span, format!("`{name}` is already declared as a parameter (a SyntaxError in JavaScript)"));
                            self.key("a local that redeclares a parameter", "");
                            redeclared = true;
                        }
                        scope.pending.insert(name);
                    }
                }
            }
        }
        if redeclared && !self.collect {
            return None;
        }
        cx.scopes.push(scope);
        let mut out = vec![];
        let mut ok = !redeclared;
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
                        for decl in &d.declarations {
                            for n in self.declared_names(&decl.id) {
                                let scope = cx.scopes.last_mut().unwrap();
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

    /// The names a declaration binds, as far as the subset tracks them: a
    /// plain identifier, or in analysis also every name in a destructuring
    /// pattern (so that a rejected destructuring is reported once).
    fn declared_names(&self, pat: &ast::BindingPattern) -> Vec<String> {
        match pat {
            ast::BindingPattern::BindingIdentifier(id) => vec![id.name.as_str().to_string()],
            _ if self.collect => pat.get_binding_identifiers().iter().map(|id| id.name.as_str().to_string()).collect(),
            _ => vec![],
        }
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
        let shadowed = !self.is_global(cx, "undefined");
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
        cx.called = false;
        let one = |kind| Some(vec![Stmt { kind, span }]);
        match s {
            Statement::EmptyStatement(_) => Some(vec![]),
            Statement::BlockStatement(b) => self.block(cx, &b.body),
            Statement::VariableDeclaration(d) => self.var_decl(cx, d),
            Statement::ExpressionStatement(e) if loop_directive(&e.expression).is_some() => {
                if !cx.invariants_seen.contains(&e.span.start) {
                    let what = if loop_directive(&e.expression).is_some_and(|d| d.0 == "decreases") { "a `decreases`" } else { "an `invariant`" };
                    self.err(codes::CONTRACT, e.span, format!("{what} directive must come first in a loop body"))?;
                }
                Some(vec![])
            }
            Statement::ExpressionStatement(e) => self.expr_stmt(cx, &e.expression),
            Statement::ReturnStatement(r) => self.ret_stmt(cx, r.argument.as_ref(), r.span),
            Statement::IfStatement(i) => {
                let cond = self.expr(cx, &i.test).and_then(|c| self.truthy(cx, c));
                if cond.is_none() && !self.collect {
                    return None;
                }
                // What the condition needs first (a copy) runs before the
                // `if`, not in its first branch.
                let mut out = std::mem::take(&mut cx.pre);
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
                let (cond, then_, else_) = (cond?, then_?, else_?);
                // `if (x === undefined) return ..`: `x` is a number after it.
                if always_exits(&i.consequent) {
                    cx.narrowed_after.extend(no);
                } else if i.alternate.as_ref().is_some_and(always_exits) {
                    cx.narrowed_after.extend(yes);
                }
                out.append(&mut one(StmtKind::If { cond, then_, else_ })?);
                Some(out)
            }
            Statement::WhileStatement(w) => {
                let (inv, dec) = self.loop_invariants(cx, &w.body)?;
                let cond = self.loop_cond(cx, &w.test);
                if cond.is_none() && !self.collect {
                    return None;
                }
                cx.loop_depth += 1;
                let body = self.sub_block(cx, &w.body);
                cx.loop_depth -= 1;
                one(StmtKind::While { cond: cond?, body: body?, step: vec![], inv, dec })
            }
            Statement::DoWhileStatement(w) => {
                // do { body } while (c)  ==>  while (true) { body } step { if (!c) break }
                let (inv, dec) = self.loop_invariants(cx, &w.body)?;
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
                one(StmtKind::While { cond: Expr::lit_bool(true, span), body, step, inv, dec })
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
            Statement::SwitchStatement(x) => self.unsupported_stmt(cx, s, x.span, "`switch`"),
            Statement::ThrowStatement(x) => self.unsupported_stmt(cx, s, x.span, "`throw`"),
            Statement::TryStatement(x) => self.unsupported_stmt(cx, s, x.span, "`try`"),
            Statement::ForInStatement(x) => self.unsupported_stmt(cx, s, x.span, "`for...in`"),
            Statement::ForOfStatement(x) => self.unsupported_stmt(cx, s, x.span, "`for...of`"),
            Statement::LabeledStatement(x) => self.unsupported_stmt(cx, s, x.span, "a labeled statement"),
            Statement::FunctionDeclaration(x) => self.unsupported(x.span, "a nested function").map(|_| vec![]),
            other => {
                self.unsupported(other.span(), "this statement");
                self.key(analyze::stmt_key(other), "").map(|_| vec![])
            }
        }
    }

    /// `return`, or the expression body of an arrow function.
    fn ret_stmt(&mut self, cx: &mut FnCx, argument: Option<&Expression>, span_o: oxc_span::Span) -> Option<Block> {
        let span = sp(span_o);
        let value = match argument {
            None => None,
            Some(e) => match self.expr(cx, e) {
                Some(v) => Some(v),
                None => {
                    if let Some(r) = &mut cx.returns {
                        r.push(None);
                    }
                    return None;
                }
            },
        };
        if let Some(r) = &mut cx.returns {
            r.push(Some(value.as_ref().map_or(TsTy::Undefined, |v| v.1)));
            return Some(vec![Stmt { kind: StmtKind::Return(None), span }]);
        }
        if cx.ret_unknown {
            return Some(vec![]);
        }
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
                self.err(codes::TYPE, span_o, format!("`return;` yields `undefined`, but `{}` returns {}", cx.name, ret.describe()))?;
                None
            }
        };
        Some(vec![Stmt { kind: StmtKind::Return(e), span }])
    }

    /// An unsupported statement. In analysis its parts are still checked,
    /// for blockers inside it.
    fn unsupported_stmt(&mut self, cx: &mut FnCx, s: &Statement, span: oxc_span::Span, what: &str) -> Option<Block> {
        self.unsupported(span, what);
        if self.collect {
            self.descend(cx, s);
        }
        None
    }

    /// Analysis: lower the parts of an unsupported statement only for their
    /// diagnostics. Bindings it introduces are poisoned, so their uses are
    /// not reported again.
    fn descend(&mut self, cx: &mut FnCx, s: &Statement) {
        match s {
            Statement::SwitchStatement(x) => {
                let _ = self.expr(cx, &x.discriminant);
                for c in &x.cases {
                    if let Some(t) = &c.test {
                        let _ = self.expr(cx, t);
                    }
                    cx.loop_depth += 1;
                    let _ = self.block(cx, &c.consequent);
                    cx.loop_depth -= 1;
                }
            }
            Statement::ThrowStatement(x) => {
                let _ = self.expr(cx, &x.argument);
            }
            Statement::TryStatement(x) => {
                let _ = self.block(cx, &x.block.body);
                if let Some(h) = &x.handler {
                    let mut scope = Scope::default();
                    if let Some(p) = &h.param {
                        for id in p.pattern.get_binding_identifiers() {
                            scope.poisoned.insert(id.name.as_str().to_string());
                        }
                    }
                    cx.scopes.push(scope);
                    let _ = self.block(cx, &h.body.body);
                    cx.scopes.pop();
                }
                if let Some(f) = &x.finalizer {
                    let _ = self.block(cx, &f.body);
                }
            }
            Statement::ForInStatement(_) | Statement::ForOfStatement(_) => {
                let (left, right, body) = match s {
                    Statement::ForInStatement(x) => (&x.left, &x.right, &x.body),
                    Statement::ForOfStatement(x) => (&x.left, &x.right, &x.body),
                    _ => unreachable!(),
                };
                let _ = self.expr(cx, right);
                let mut scope = Scope::default();
                if let ast::ForStatementLeft::VariableDeclaration(d) = left {
                    for decl in &d.declarations {
                        for id in decl.id.get_binding_identifiers() {
                            scope.poisoned.insert(id.name.as_str().to_string());
                        }
                    }
                }
                cx.scopes.push(scope);
                cx.loop_depth += 1;
                let _ = self.sub_block(cx, body);
                cx.loop_depth -= 1;
                cx.scopes.pop();
            }
            Statement::LabeledStatement(x) => {
                let _ = self.sub_block(cx, &x.body);
            }
            _ => {}
        }
        cx.pre.clear();
    }

    /// `"invariant <expr>"` and `"decreases <expr>, .."` directives at the
    /// start of a loop body, in any order: facts that hold each time the
    /// loop is about to test its condition, and the loop's termination
    /// measure (at most one).
    fn loop_invariants(&mut self, cx: &mut FnCx, body: &Statement) -> Option<(Vec<Expr>, Vec<Expr>)> {
        let Statement::BlockStatement(b) = body else { return Some((vec![], vec![])) };
        let mut out = vec![];
        let mut dec: Option<Vec<Expr>> = None;
        for st in &b.body {
            let Statement::ExpressionStatement(e) = st else { break };
            let Some((word, text, offset)) = loop_directive(&e.expression) else { break };
            cx.invariants_seen.insert(e.span.start);
            if word == "invariant" {
                out.push(self.clause(cx, text, offset as usize, e.span, "invariant")?);
            } else if dec.is_some() {
                self.err(codes::CONTRACT, e.span, "a loop states at most one `decreases` measure (list its clauses in one: \"decreases a, b\")")?;
            } else {
                cx.decreases_stated = true;
                dec = Some(self.measure_clauses(cx, text, offset as usize, e.span)?);
            }
        }
        Some((out, dec.unwrap_or_default()))
    }

    /// The clauses of a `"decreases e1, e2, .."` directive written at
    /// `offset` in the file: `number` expressions under contract semantics
    /// (IEEE doubles, as in every TypeScript clause), compared
    /// lexicographically. Where the measure must decrease, each clause must
    /// be a natural number: the prover proves it finite, integral and
    /// non-negative, and never assumes it.
    fn measure_clauses(&mut self, cx: &mut FnCx, text: &str, offset: usize, span: oxc_span::Span) -> Option<Vec<Expr>> {
        let allocator = Allocator::default();
        let parsed = if text.trim().is_empty() {
            Err(())
        } else {
            let mut padded = " ".repeat(offset);
            padded.push_str(text);
            Parser::new(&allocator, allocator.alloc_str(&padded), SourceType::ts()).parse_expression().map_err(|_| ())
        };
        let Ok(expr) = parsed else {
            self.err(codes::CONTRACT, span, "cannot parse the `decreases` clauses as a list of expressions")?;
            return None;
        };
        // `a, b` is the list; `(a, b)` would be one comma expression.
        let items: Vec<&Expression> = match &expr {
            Expression::SequenceExpression(q) => q.expressions.iter().collect(),
            e => vec![e],
        };
        let mut out = vec![];
        let mut ok = true;
        for e in items {
            cx.conditional_depth += 1;
            let lowered = self.expr(cx, e);
            cx.conditional_depth -= 1;
            let Some((x, t)) = lowered else {
                ok = false;
                continue;
            };
            if t != TsTy::Number || x.ty != Ty::F64 {
                let mut d = Diagnostic::error(codes::CONTRACT, sp(e.span()), format!("a `decreases` measure must be a `number`, not `{}`", t.describe()));
                if matches!(t, TsTy::NumberOrUndefined | TsTy::ByteOrUndefined) {
                    d = d.with_help("narrow it first, or give the missing case a value (`?? 0`)");
                }
                self.diags.push(d);
                ok = false;
                continue;
            }
            out.push(x);
        }
        ok.then_some(out)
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
        let mut ok = true;
        match &f.init {
            None => {}
            Some(ast::ForStatementInit::VariableDeclaration(d)) => {
                for decl in &d.declarations {
                    if let ast::BindingPattern::BindingIdentifier(id) = &decl.id {
                        let name = id.name.as_str().to_string();
                        // `var` may repeat (it is rejected as unsupported).
                        let var = d.kind == ast::VariableDeclarationKind::Var;
                        let twice = !var && cx.scopes.last().unwrap().pending.contains(&name);
                        let reserved = if var { reserved_binding(&name, cx.strict, cx.module, cx.await_reserved) } else { reserved_lexical(&name, cx.strict, cx.module, cx.await_reserved) };
                        if twice || reserved {
                            let m = if reserved {
                                format!("`{name}` cannot be declared {}", reserved_where(cx.esm, cx.module, cx.strict))
                            } else {
                                format!("`{name}` is declared twice in this loop head")
                            };
                            self.diags.push(early_error(decl.span, m));
                            self.key("a JavaScript early error (`SyntaxError`)", "");
                            if !self.collect {
                                return None;
                            }
                            ok = false;
                        }
                        cx.scopes.last_mut().unwrap().pending.insert(name);
                    }
                }
                match self.var_decl(cx, d) {
                    Some(mut b) => {
                        out.append(&mut cx.pre);
                        out.append(&mut b);
                    }
                    None if self.collect => {
                        cx.pre.clear();
                        ok = false;
                        let scope = cx.scopes.last_mut().unwrap();
                        for decl in &d.declarations {
                            for id in decl.id.get_binding_identifiers() {
                                let n = id.name.as_str().to_string();
                                if scope.pending.remove(&n) || !scope.names.contains_key(&n) {
                                    scope.poisoned.insert(n);
                                }
                            }
                        }
                    }
                    None => return None,
                }
            }
            Some(init) => {
                let e = init.as_expression()?;
                match self.expr_stmt(cx, e) {
                    Some(mut b) => {
                        out.append(&mut cx.pre);
                        out.append(&mut b);
                    }
                    None if self.collect => {
                        cx.pre.clear();
                        ok = false;
                    }
                    None => return None,
                }
            }
        }
        let (inv, dec) = self.loop_invariants(cx, &f.body)?;
        let cond = match &f.test {
            Some(t) => {
                let c = self.loop_cond(cx, t);
                if c.is_none() && !self.collect {
                    return None;
                }
                c
            }
            None => Some(Expr::lit_bool(true, span)),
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
        let (cond, body, step) = (cond?, body?, step?);
        if !ok {
            return None;
        }
        out.push(Stmt { kind: StmtKind::While { cond, body, step, inv, dec }, span });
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
                if let ast::AssignmentTarget::ComputedMemberExpression(m) = &a.left {
                    return self.element_assignment(cx, m, a, span);
                }
                let ast::AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left else {
                    self.unsupported(a.span, "assigning to anything but a local variable");
                    self.key(analyze::target_key(&a.left, "assigning to"), "")?;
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
                    let op = self.assignment_op(a)?;
                    let cur = (Expr::var(b.var, b.ty.core(), sp(id.span)), b.ty);
                    self.binary(cx, op, cur, rhs, a.span)?
                };
                let value = self.coerce(cx, value, b.ty, span)?;
                Some(vec![Stmt { kind: StmtKind::Assign { var: b.var, value }, span }])
            }
            Expression::UpdateExpression(u) => {
                if let ast::SimpleAssignmentTarget::ComputedMemberExpression(m) = &u.argument {
                    // `a[i]++`: ToNumber of the element, plus one.
                    let (mut out, slice, mut index) = self.element_target(cx, m)?;
                    let old = self.element_value(cx, &mut out, &slice, &mut index, span);
                    let old = self.number(cx, old, u.span)?;
                    let op = if u.operator == ast::UpdateOperator::Increment { BinOp::Add } else { BinOp::Sub };
                    let value = Expr::binary(op, old, Expr::lit_f64(1.0, span), Ty::F64, span);
                    out.push(js_store(slice, index, value, span));
                    return Some(out);
                }
                let ast::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument else {
                    self.unsupported(u.span, "updating anything but a local variable");
                    self.key(analyze::simple_target_key(&u.argument), "")?;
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

    /// The binary operator of a compound assignment.
    fn assignment_op(&mut self, a: &ast::AssignmentExpression) -> Option<ast::BinaryOperator> {
        use ast::AssignmentOperator as A;
        Some(match a.operator {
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
                self.unsupported(a.span, "this assignment operator");
                self.key("a logical or `**` assignment operator", a.operator.as_str())?;
                return None;
            }
        })
    }

    /// `a[i] = v` and `a[i] op= v` on a `Uint8Array`. JavaScript evaluates
    /// the array, the index, (for `op=`) the element, then `v`, and stores
    /// `ToUint8(v)` if the index names an element. The statements keep that
    /// order; `JsStore` evaluates its operands in order too.
    fn element_assignment(&mut self, cx: &mut FnCx, m: &ast::ComputedMemberExpression, a: &ast::AssignmentExpression, span: Span) -> Option<Block> {
        let (mut out, slice, mut index) = self.element_target(cx, m)?;
        let value = if a.operator == ast::AssignmentOperator::Assign {
            let v = self.expr(cx, &a.right)?;
            out.append(&mut cx.pre);
            v
        } else {
            let op = self.assignment_op(a)?;
            let old = self.element_value(cx, &mut out, &slice, &mut index, span);
            let rhs = self.expr(cx, &a.right)?;
            out.append(&mut cx.pre);
            self.binary(cx, op, old, rhs, a.span)?
        };
        let value = self.number(cx, value, a.right.span())?;
        out.push(js_store(slice, index, value, span));
        Some(out)
    }

    /// The array and index of an element that is assigned, and the
    /// statements that come before them. The array is a variable. An index
    /// may be `i++` (or `--i`, and so on) on a local: the only assignment
    /// used as a value.
    fn element_target(&mut self, cx: &mut FnCx, m: &ast::ComputedMemberExpression) -> Option<(Block, Expr, Expr)> {
        let obj = self.expr(cx, &m.object)?;
        if obj.1 != TsTy::Bytes {
            self.unsupported(m.span, &format!("assigning to an element of {}", obj.1.describe()));
            self.key("assigning to an element of something other than a `Uint8Array`", obj.1.describe())?;
            return None;
        }
        let mut out = std::mem::take(&mut cx.pre);
        let slice = if matches!(obj.0.kind, ExprKind::Var(_)) { obj.0 } else { hidden_let(cx, &mut out, obj.0) };
        let index = if let Expression::UpdateExpression(u) = m.expression.without_parentheses() {
            let ast::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument else {
                self.unsupported(u.span, "`++`/`--` used as a value")?;
                return None;
            };
            let mut update = self.expr_stmt(cx, m.expression.without_parentheses())?;
            let b = self.lookup(cx, id.name.as_str(), id.span)?;
            let now = Expr::var(b.var, Ty::F64, sp(id.span));
            let index = if u.prefix { now } else { hidden_let(cx, &mut out, now) };
            out.append(&mut update);
            index
        } else {
            let i = self.expr(cx, &m.expression)?;
            let i = self.number(cx, i, m.expression.span())?;
            out.append(&mut cx.pre);
            i
        };
        Some((out, slice, index))
    }

    /// The element's value before a compound assignment, read now. The read
    /// and the store both use `index`, which JavaScript evaluates once: it
    /// becomes a variable unless it is one or a literal.
    fn element_value(&mut self, cx: &mut FnCx, out: &mut Block, slice: &Expr, index: &mut Expr, span: Span) -> TExpr {
        if !matches!(index.kind, ExprKind::Var(_) | ExprKind::Lit(_)) {
            let i = index.clone();
            *index = hidden_let(cx, out, i);
        }
        let read = Expr::intrinsic(Intrinsic::JsIndex, vec![slice.clone(), index.clone()], TsTy::ByteOrUndefined.core(), span);
        (hidden_let(cx, out, read), TsTy::ByteOrUndefined)
    }

    // ---- names --------------------------------------------------------------

    fn lookup(&mut self, cx: &FnCx, name: &str, span: oxc_span::Span) -> Option<Binding> {
        for scope in cx.scopes.iter().rev() {
            if scope.poisoned.contains(name) && !scope.names.contains_key(name) {
                self.hidden += 1;
                return None;
            }
            if scope.pending.contains(name) {
                self.err(codes::TDZ, span, format!("`{name}` is used before its declaration"))?;
            }
            if let Some(b) = scope.names.get(name) {
                return Some(*b);
            }
        }
        if self.sigs.contains_key(name) || self.non_native.contains(name) || self.partial.contains_key(name) || self.pending.contains_key(name) {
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
                // A top-level declaration of `undefined`, `NaN` or
                // `Infinity` hides the global one.
                let global = self.is_global(cx, name);
                if !shadowed {
                    if let (Some(t), "result") = (cx.result_ty, name) {
                        let r = Expr::new(ExprKind::Result, t.core(), span);
                        return Some(if cx.narrowed.contains(&Narrow::Result) { narrowed(r, t, span) } else { (r, t) });
                    }
                    match name {
                        _ if !global => {}
                        "undefined" => return Some((Expr::new(ExprKind::Lit(Lit::Unit), Ty::Unit, span), TsTy::Undefined)),
                        "NaN" => return Some((Expr::lit_f64(f64::NAN, span), TsTy::Number)),
                        "Infinity" => return Some((Expr::lit_f64(f64::INFINITY, span), TsTy::Number)),
                        _ => {}
                    }
                    if !cx.scopes.iter().any(|s| s.poisoned.contains(name)) {
                        if let Some(k) = self.consts.get(name).copied() {
                            return self.module_const(cx, name, k, id.span);
                        }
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
                    let shadowed = !self.is_global(cx, obj.name.as_str());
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
                self.unsupported(s.span, "`new`");
                let callee = match s.callee.without_parentheses() {
                    Expression::Identifier(id) => id.name.as_str().to_string(),
                    other => self.file.snippet(sp(other.span())).chars().take(40).collect(),
                };
                self.key("`new`", callee)?;
                None
            }
            other => {
                self.unsupported(other.span(), "this expression");
                let (reason, detail) = analyze::expr_key(other);
                self.key(reason, detail)?;
                None
            }
        }
    }

    /// `name` means the global of that name: no local, parameter or
    /// top-level declaration hides it, including one whose declaration
    /// has not run yet (its temporal dead zone) or was rejected.
    fn is_global(&self, cx: &FnCx, name: &str) -> bool {
        !self.module_names.contains(name)
            && !cx.scopes.iter().any(|s| s.names.contains_key(name) || s.pending.contains(name) || s.poisoned.contains(name))
    }

    /// A read of the module-level constant `name`, as its literal. It must
    /// be initialized whenever this function can run: declared in an
    /// earlier statement than a candidate that is not hoisted, or, for a
    /// function declaration, before any code in the module can run.
    fn module_const(&mut self, cx: &FnCx, name: &str, k: ModuleConst, span_o: oxc_span::Span) -> Option<TExpr> {
        let span = sp(span_o);
        let initialized = if cx.hoisted { k.initialized_first } else { k.order < cx.order };
        if !initialized {
            self.diags.push(
                Diagnostic::error(
                    codes::UNKNOWN_NAME,
                    span,
                    format!("`{name}` is a module-level constant, but `{}` could run before it is initialized", cx.name),
                )
                .with_note(if cx.hoisted {
                    "a function declaration can be called before the rest of the module runs: by earlier top-level code, or by a module this one imports (through an import cycle)"
                } else {
                    "it is declared after this function"
                })
                .with_help("declare the constant before any top-level code that runs, or move the import of other modules' values out of this file"),
            );
            self.key("a module-level constant that may be read before it is initialized", name);
            return None;
        }
        Some(match k.value {
            ConstValue::Number(v) => (Expr::lit_f64(v, span), TsTy::Number),
            ConstValue::Boolean(b) => (Expr::lit_bool(b, span), TsTy::Boolean),
        })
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
            // Not by swapping the operands: a call on the left may write the
            // element that the right side reads.
            (Number, b) if maybe(b) => {
                let b = self.number(cx, r, oxc_span::Span::new(span.lo, span.hi))?;
                Some(Expr::binary(BinOp::Eq, l.0, b, Ty::Bool, span))
            }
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
                // Analysis: calling a rejected local (a closure, a callback
                // parameter) was reported where it was declared.
                if self.collect && cx.scopes.iter().any(|s| s.poisoned.contains(name)) && !cx.scopes.iter().any(|s| s.names.contains_key(name)) {
                    self.hidden += 1;
                    return None;
                }
                // A local or parameter of this name hides the function, and
                // calling a number, boolean or view throws a TypeError.
                if cx.scopes.iter().any(|s| s.names.contains_key(name) || s.pending.contains(name)) {
                    let b = self.lookup(cx, name, id.span)?;
                    self.unsupported(c.span, &format!("calling the local `{name}`, a {},", b.ty.describe()));
                    self.key("calling a value that is not a function name", "a local variable");
                    return None;
                }
                if self.pending.contains_key(name) && !self.sigs.contains_key(name) {
                    // Its return type is not inferred yet.
                    self.blocked_on_pending = true;
                    return None;
                }
                let Some(sig) = self.sigs.get(name).cloned() else {
                    if self.collect && self.partial.contains_key(name) {
                        // Analysis: a call to a rejected candidate. It blocks
                        // this function through the callee's own blockers.
                        self.calls.push((cx.name.clone(), name.to_string()));
                        return None;
                    }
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
                self.calls.push((cx.name.clone(), name.to_string()));
                if args.len() < sig.required || args.len() > sig.params.len() {
                    let n = if sig.required == sig.params.len() {
                        format!("{}", sig.required)
                    } else {
                        format!("{} to {}", sig.required, sig.params.len())
                    };
                    self.err(codes::ARITY, c.span, format!("`{name}` takes {n} arguments but {} were given", args.len()))?;
                }
                let mut vals = vec![];
                let given = args.len();
                for ((_, a), p) in args.into_iter().zip(&sig.params) {
                    vals.push(self.coerce(cx, a, *p, span)?);
                }
                // A missing argument is `undefined`.
                for p in &sig.params[given..] {
                    vals.push(Expr::new(ExprKind::None, p.core(), span));
                }
                cx.called = true;
                Some((Expr::new(ExprKind::Call(sig.id, vals), sig.ret.core(), span), sig.ret))
            }
            Expression::StaticMemberExpression(m) => {
                let method = m.property.name.as_str();
                if let Expression::Identifier(obj) = &m.object {
                    if obj.name.as_str() == "Math" && self.is_global(cx, "Math") {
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
                        let as_slice = Expr::intrinsic(Intrinsic::VecAsSlice, vec![Expr::var(v, vec_ty, span)], TsTy::Bytes.core(), span);
                        if cx.called {
                            // An earlier part of the statement called a
                            // function, which may have written the bytes:
                            // copy them here, not ahead of the statement.
                            return Some((let_in((v, copy), as_slice, span), TsTy::Bytes));
                        }
                        cx.pre.push(Stmt { kind: StmtKind::Let { var: v, init: copy }, span });
                        Some((as_slice, TsTy::Bytes))
                    }
                    _ => {
                        self.unsupported(c.span, &format!("calling `{method}` on {}", recv.1.describe()))?;
                        None
                    }
                }
            }
            other => {
                self.unsupported(other.span(), "this kind of call");
                let (reason, detail) = analyze::expr_key(other);
                self.key("calling a value that is not a function name", if reason.is_empty() { detail } else { reason })?;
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

/// `<ArrayBuffer>`, `<ArrayBufferLike>` or `<SharedArrayBuffer>`, as in
/// `Uint8Array<ArrayBuffer>`.
fn buffer_type_argument(args: &[ast::TSType]) -> bool {
    match args {
        [ast::TSType::TSTypeReference(r)] if r.type_arguments.is_none() => {
            matches!(&r.type_name, ast::TSTypeName::IdentifierReference(id) if matches!(id.name.as_str(), "ArrayBuffer" | "ArrayBufferLike" | "SharedArrayBuffer"))
        }
        _ => false,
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

/// A loop directive, `"invariant <expr>"` or `"decreases <expr>, .."`: its
/// word, its clause and the clause's offset in the file. `"invariant x"`
/// is one, and so are `"decreases"` alone, `" decreases x"` and
/// `"decreases\tx"`, so a measure is never ignored for its spacing (one
/// that cannot be read is an error).
fn loop_directive<'a>(e: &'a Expression) -> Option<(&'static str, &'a str, u32)> {
    let Expression::StringLiteral(l) = e else { return None };
    let raw = l.raw.as_ref()?.as_str();
    let inner = &raw[1..raw.len().saturating_sub(1)];
    if let Some(rest) = inner.strip_prefix("invariant ") {
        return Some(("invariant", rest, l.span.start + 1 + "invariant ".len() as u32));
    }
    let lead = inner.len() - inner.trim_start().len();
    let rest = inner[lead..].strip_prefix("decreases")?;
    if !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    Some(("decreases", rest, l.span.start + 1 + (lead + "decreases".len()) as u32))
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

/// Bind `e` to a new local in `out`; the local.
fn hidden_let(cx: &mut FnCx, out: &mut Block, e: Expr) -> Expr {
    let (ty, span) = (e.ty.clone(), e.span);
    let var = new_hidden_local(cx, ty.clone(), span);
    out.push(Stmt { kind: StmtKind::Let { var, init: e }, span });
    Expr::var(var, ty, span)
}

/// `slice[index] = ToUint8(value)`.
fn js_store(slice: Expr, index: Expr, value: Expr, span: Span) -> Stmt {
    let value = Expr::intrinsic(Intrinsic::JsToUint8, vec![value], Ty::Int(IntTy::U8), span);
    Stmt { kind: StmtKind::JsStore { slice, index, value }, span }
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
