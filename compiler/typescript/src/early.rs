//! The early errors of a whole file that depend on strict mode code, and
//! the TypeScript that Node's type stripping refuses.
//!
//! Node runs a `.ts` file in two steps, and each rejects code of its own:
//!
//! 1. Type stripping (amaro, built on swc) parses the TypeScript. It parses
//!    a file with an `import` or `export` statement (type-only ones
//!    included) as a module, and any other file as a script. It treats code
//!    as strict mode code in a module, in a class, and after a directive
//!    prologue whose first statement starts with the token `"use strict"`
//!    (also `"use strict" + 1`, but not a `"use strict"` after another
//!    directive). It checks the names bound in TypeScript-only code too
//!    (`declare const eval: any`, an overload's parameters, the parameters of
//!    a function type), but not object-pattern shorthands (`{ eval }`). It
//!    rejects legacy octal literals (`010`) and `with` everywhere.
//! 2. V8 runs the stripped code as an ES module or as CommonJS. It treats
//!    code as strict mode code in a module, in a class, and under a
//!    `"use strict"` directive of the stripped code, so also one after
//!    erased statements or written `"use strict" as any`. It sees only the
//!    code that survives stripping.
//!
//! A check that both make applies where either sees strict mode code; a
//! check only V8 makes (`delete x`, `"\8"`, `"\08"`, repeated parameters)
//! applies only where V8 does.

use std::collections::HashSet;

use oxc_ast::ast::{self, Expression};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;
use zoni_core::Diagnostic;

use crate::{Loading, ModuleKind, codes, early_error, erased_namespace, has_use_strict, sp};

/// Words reserved in strict mode code. `eval` and `arguments` can be
/// referenced, but not bound or assigned.
const STRICT_RESERVED: [&str; 9] = ["implements", "interface", "let", "package", "private", "protected", "public", "static", "yield"];

/// Whether swc reads the body with the directive prologue `directives` and
/// statements `body` as strict mode code: its first statement starts with
/// the token `"use strict"` or `'use strict'`, unescaped.
pub(crate) fn swc_use_strict(text: &str, directives: &[ast::Directive], body: &[ast::Statement]) -> bool {
    let first = match (directives.first(), body.first()) {
        (Some(d), _) => d.span.start,
        (None, Some(s)) => s.span().start,
        (None, None) => return false,
    };
    let rest = &text[first as usize..];
    rest.starts_with("\"use strict\"") || rest.starts_with("'use strict'")
}

/// What the walk found: JavaScript and TypeScript early errors, which every
/// command reports, and the TypeScript that type stripping refuses
/// (`ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX`, and what V8 cannot run after
/// stripping), which only matters to code that Node runs (not to
/// `zoni analyze`, which scores TypeScript usually compiled by `tsc`).
pub(crate) struct Found {
    pub early: Vec<Diagnostic>,
    pub refusals: Vec<Diagnostic>,
}

/// Walk `program`, loaded as `loading` says, for the checks listed in the
/// module documentation. Top-level native functions (`natives`, by span)
/// are left to the lowerer for the names they bind and reference and for
/// their parameter lists, which it reports function by function.
pub(crate) fn walk_program(program: &ast::Program, loading: &Loading, natives: &HashSet<oxc_span::Span>) -> Found {
    let esm = loading.kind == ModuleKind::Esm;
    let text = program.source_text;
    let mut w = Walker {
        text,
        esm,
        imports: loading.imports,
        v8: esm || has_use_strict(&program.directives, &program.body),
        swc: loading.imports || swc_use_strict(text, &program.directives, &program.body),
        kept: true,
        in_type: false,
        ambient: false,
        native: false,
        method: false,
        lexical: false,
        shorthand: false,
        natives,
        found: Found { early: vec![], refusals: vec![] },
    };
    w.visit_program(program);
    if loading.imports || esm {
        for c in &program.comments {
            let at = &text[c.span.start as usize..];
            if at.starts_with("<!--") || at.starts_with("-->") {
                let s = oxc_span::Span::new(c.span.start, c.span.start + if at.starts_with("<!--") { 4 } else { 3 });
                w.found.early.push(early_error(s, "an HTML-like comment (`<!--` or `-->`) is not allowed in a module, nor in a file with an `import` or `export` statement (Node's type stripping parses it as a module)".into()));
            }
        }
    }
    w.found
}

struct Walker<'t> {
    text: &'t str,
    esm: bool,
    /// swc parses the file as a module (`Loading::imports`).
    imports: bool,
    /// V8 runs the current code as strict mode code.
    v8: bool,
    /// swc parses the current code as strict mode code.
    swc: bool,
    /// The current code survives type stripping, so V8 sees it.
    kept: bool,
    /// Inside a type: names in it are not references.
    in_type: bool,
    /// Inside `declare namespace`, `declare module ".."` or `declare global`.
    ambient: bool,
    /// Inside a top-level native function.
    native: bool,
    /// The next function visited is a method (unique parameter names).
    method: bool,
    /// Visiting the binding pattern of a `let` or `const` declarator.
    lexical: bool,
    /// Visiting the value of an object-pattern shorthand (`{ eval }`),
    /// which swc does not check.
    shorthand: bool,
    natives: &'t HashSet<oxc_span::Span>,
    found: Found,
}

#[derive(Clone, Copy)]
struct State {
    v8: bool,
    swc: bool,
    kept: bool,
    in_type: bool,
    ambient: bool,
    native: bool,
    lexical: bool,
    shorthand: bool,
}

/// `e` without parentheses and TypeScript-only wrappers (`as`,
/// `satisfies`, `!`, `<T>e`, `e<T>`), which type stripping removes.
fn peel<'b, 'a>(mut e: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSAsExpression(x) => &x.expression,
            Expression::TSSatisfiesExpression(x) => &x.expression,
            Expression::TSNonNullExpression(x) => &x.expression,
            Expression::TSTypeAssertion(x) => &x.expression,
            Expression::TSInstantiationExpression(x) => &x.expression,
            _ => return e,
        }
    }
}

fn simple_params(params: &ast::FormalParameters) -> bool {
    params.rest.is_none() && params.items.iter().all(|p| p.initializer.is_none() && matches!(p.pattern, ast::BindingPattern::BindingIdentifier(_)))
}

impl<'t> Walker<'t> {
    fn save(&self) -> State {
        State {
            v8: self.v8,
            swc: self.swc,
            kept: self.kept,
            in_type: self.in_type,
            ambient: self.ambient,
            native: self.native,
            lexical: self.lexical,
            shorthand: self.shorthand,
        }
    }

    fn restore(&mut self, s: State) {
        self.v8 = s.v8;
        self.swc = s.swc;
        self.kept = s.kept;
        self.in_type = s.in_type;
        self.ambient = s.ambient;
        self.native = s.native;
        self.lexical = s.lexical;
        self.shorthand = s.shorthand;
    }

    /// Names are restricted as in strict mode code: swc or V8 (on code it
    /// sees) treats the current code as strict.
    fn strict_names(&self) -> bool {
        self.swc || (self.kept && self.v8)
    }

    /// `await` cannot be a name: swc parses the file as a module, or V8
    /// runs the code as one.
    fn await_reserved(&self) -> bool {
        self.imports || (self.kept && self.esm)
    }

    fn where_(&self) -> &'static str {
        if self.kept && self.esm {
            "in a module"
        } else if self.imports {
            "in a file with an `import` or `export` statement (Node's type stripping parses it as a module)"
        } else {
            "in strict mode code"
        }
    }

    fn error(&mut self, span: oxc_span::Span, msg: String) {
        self.found.early.push(early_error(span, msg));
    }

    fn refuse(&mut self, span: oxc_span::Span, what: &str) {
        self.found.refusals.push(
            Diagnostic::error(codes::PARSE, sp(span), format!("Node's type stripping does not support {what}, so Node refuses to load this file"))
                .with_note("Node 26 runs a `.ts` file by erasing its types (strip-only mode), which supports only TypeScript that erases to JavaScript; see docs/TYPESCRIPT_SUBSET.md, \"Early errors\""),
        );
    }

    /// A binding of `id`, which is lexical (`let`, `const`) if `lexical`.
    fn binding(&mut self, id: &ast::BindingIdentifier) {
        if self.native {
            return;
        }
        let name = id.name.as_str();
        let strict = if self.shorthand { self.kept && self.v8 } else { self.strict_names() };
        let reserved = strict && (STRICT_RESERVED.contains(&name) || name == "eval" || name == "arguments");
        if reserved || (name == "await" && self.await_reserved()) {
            let w = self.where_();
            self.error(id.span, format!("`{name}` cannot be declared {w}"));
        } else if self.lexical && name == "let" {
            self.error(id.span, "`let` cannot be declared with `let`, `const` or `class`".into());
        }
    }

    /// The parameter list of a function that is not native and that type
    /// stripping keeps: V8 rejects a repeated name in strict mode code, and
    /// anywhere for an arrow function, a method or a list that is not simple;
    /// and a `"use strict"` directive with a list that is not simple.
    fn parameter_list(&mut self, params: &ast::FormalParameters, unique: bool, own_strict: bool, span: oxc_span::Span) {
        if self.native || !self.kept {
            return;
        }
        let simple = simple_params(params);
        if !simple && own_strict {
            self.error(span, "a function with a default, destructuring or rest parameter cannot have a `\"use strict\"` directive".into());
        }
        if unique || !simple {
            let mut seen = HashSet::new();
            let rest = params.rest.iter().flat_map(|r| r.rest.argument.get_binding_identifiers());
            for id in params.items.iter().flat_map(|p| p.pattern.get_binding_identifiers()).chain(rest) {
                if !seen.insert(id.name.as_str()) {
                    self.error(id.span, format!("the parameter `{}` is declared twice", id.name));
                }
            }
        }
    }

    /// Enter a type: names in it are not references, and V8 never sees it.
    fn enter_type(&mut self) -> State {
        let s = self.save();
        self.in_type = true;
        self.kept = false;
        s
    }
}

impl<'a, 't> Visit<'a> for Walker<'t> {
    fn visit_binding_identifier(&mut self, it: &ast::BindingIdentifier<'a>) {
        self.binding(it);
    }

    fn visit_identifier_reference(&mut self, it: &ast::IdentifierReference<'a>) {
        if self.native || self.in_type {
            return;
        }
        let name = it.name.as_str();
        if (self.strict_names() && STRICT_RESERVED.contains(&name)) || (name == "await" && self.await_reserved()) {
            let w = self.where_();
            self.error(it.span, format!("`{name}` is a reserved word {w} and cannot be used as a name"));
        }
    }

    fn visit_label_identifier(&mut self, it: &ast::LabelIdentifier<'a>) {
        let name = it.name.as_str();
        if (self.strict_names() && STRICT_RESERVED.contains(&name)) || (name == "await" && self.await_reserved()) {
            let w = self.where_();
            self.error(it.span, format!("`{name}` cannot be a label {w}"));
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &ast::SimpleAssignmentTarget<'a>) {
        use ast::SimpleAssignmentTarget as T;
        let name = match it {
            T::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
            T::TSAsExpression(x) => peel(&x.expression).get_identifier_reference().map(|i| i.name.as_str()),
            T::TSSatisfiesExpression(x) => peel(&x.expression).get_identifier_reference().map(|i| i.name.as_str()),
            T::TSNonNullExpression(x) => peel(&x.expression).get_identifier_reference().map(|i| i.name.as_str()),
            T::TSTypeAssertion(x) => peel(&x.expression).get_identifier_reference().map(|i| i.name.as_str()),
            _ => None,
        };
        if let Some(name @ ("eval" | "arguments")) = name {
            if self.strict_names() {
                self.error(it.span(), format!("`{name}` cannot be assigned to in strict mode code"));
            }
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_assignment_target_property_identifier(&mut self, it: &ast::AssignmentTargetPropertyIdentifier<'a>) {
        let name = it.binding.name.as_str();
        if matches!(name, "eval" | "arguments") && self.kept && self.v8 {
            self.error(it.binding.span, format!("`{name}` cannot be assigned to in strict mode code"));
        }
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_binding_property(&mut self, it: &ast::BindingProperty<'a>) {
        let s = self.save();
        self.visit_property_key(&it.key);
        self.shorthand = it.shorthand;
        self.visit_binding_pattern(&it.value);
        self.restore(s);
    }

    fn visit_variable_declaration(&mut self, it: &ast::VariableDeclaration<'a>) {
        let s = self.save();
        if it.declare {
            self.kept = false;
        }
        for d in &it.declarations {
            self.lexical = it.kind != ast::VariableDeclarationKind::Var;
            self.visit_binding_pattern(&d.id);
            self.lexical = false;
            if let Some(t) = &d.type_annotation {
                self.visit_ts_type_annotation(t);
            }
            if let Some(init) = &d.init {
                self.visit_expression(init);
            }
        }
        self.restore(s);
    }

    fn visit_numeric_literal(&mut self, it: &ast::NumericLiteral<'a>) {
        let raw = &self.text[it.span.start as usize..it.span.end as usize];
        let b = raw.as_bytes();
        if b.len() >= 2 && b[0] == b'0' && b[1].is_ascii_digit() {
            if b.iter().all(|c| (b'0'..=b'7').contains(c)) {
                self.error(it.span, format!("the legacy octal literal `{raw}` is not allowed in TypeScript (Node's type stripping rejects it; write `0o{}`)", &raw[1..]));
            } else if self.strict_names() {
                self.error(it.span, format!("the decimal literal `{raw}`, with a leading zero, is not allowed in strict mode code"));
            }
        }
    }

    fn visit_string_literal(&mut self, it: &ast::StringLiteral<'a>) {
        let raw = self.text[it.span.start as usize..it.span.end as usize].as_bytes();
        let (mut octal, mut v8_only) = (false, false);
        let mut i = 0;
        while i + 1 < raw.len() {
            if raw[i] != b'\\' {
                i += 1;
                continue;
            }
            match raw[i + 1] {
                b'0' => match raw.get(i + 2) {
                    Some(b'0'..=b'7') => octal = true,
                    Some(b'8' | b'9') => v8_only = true,
                    _ => {}
                },
                b'1'..=b'7' => octal = true,
                b'8' | b'9' => v8_only = true,
                _ => {}
            }
            i += 2;
        }
        if (octal && self.strict_names()) || ((octal || v8_only) && self.kept && self.v8) {
            self.error(it.span, "a legacy octal escape (`\\1`, `\\01`) or `\\8`, `\\9` is not allowed in a string in strict mode code".into());
        }
    }

    fn visit_unary_expression(&mut self, it: &ast::UnaryExpression<'a>) {
        if it.operator == ast::UnaryOperator::Delete && self.kept && self.v8 && matches!(peel(&it.argument), Expression::Identifier(_)) {
            self.error(it.span, "`delete` of a plain name is not allowed in strict mode code".into());
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &ast::BinaryExpression<'a>) {
        // In a module, oxc reads `a <!--b` as `a < !--b`; swc and V8 reject
        // the HTML-like comment.
        if it.operator == ast::BinaryOperator::LessThan && (self.esm || self.imports) {
            let r = it.right.span().start as usize;
            if r > 0 && self.text.as_bytes()[r - 1] == b'<' && self.text[r..].starts_with("!--") {
                self.error(oxc_span::Span::new(r as u32 - 1, r as u32 + 3), "an HTML-like comment (`<!--`) is not allowed in a module".into());
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_with_statement(&mut self, it: &ast::WithStatement<'a>) {
        self.error(it.span, "a `with` statement is not allowed in TypeScript (Node's type stripping rejects it)".into());
        walk::walk_with_statement(self, it);
    }

    fn visit_function(&mut self, f: &ast::Function<'a>, _flags: ScopeFlags) {
        let s = self.save();
        let method = std::mem::take(&mut self.method);
        self.lexical = false;
        self.shorthand = false;
        if f.declare || f.body.is_none() {
            self.kept = false;
        }
        let (own_v8, own_swc) = match &f.body {
            Some(b) => (has_use_strict(&b.directives, &b.statements), swc_use_strict(self.text, &b.directives, &b.statements)),
            None => (false, false),
        };
        // The name: V8 checks it as strict mode code if the function's own
        // body is (swc only by the code around it).
        if let Some(id) = &f.id {
            let before = self.found.early.len();
            self.binding(id);
            let name = id.name.as_str();
            if self.found.early.len() == before && !self.native && self.kept && own_v8 && (STRICT_RESERVED.contains(&name) || name == "eval" || name == "arguments") {
                self.error(id.span, format!("`{name}` cannot name a function whose code is strict mode code"));
            }
        }
        // The lowerer checks the rest of a native function.
        if self.natives.contains(&f.span) {
            self.native = true;
        }
        self.v8 = self.v8 || own_v8;
        if let Some(t) = &f.type_parameters {
            self.visit_ts_type_parameter_declaration(t);
        }
        if let Some(t) = &f.this_param {
            self.visit_ts_this_parameter(t);
        }
        self.parameter_list(&f.params, self.v8 || method, own_v8, f.span);
        self.visit_formal_parameters(&f.params);
        if let Some(t) = &f.return_type {
            self.visit_ts_type_annotation(t);
        }
        if let Some(b) = &f.body {
            self.swc = self.swc || own_swc;
            self.visit_function_body(b);
        }
        self.restore(s);
    }

    fn visit_arrow_function_expression(&mut self, f: &ast::ArrowFunctionExpression<'a>) {
        let s = self.save();
        self.method = false;
        self.lexical = false;
        self.shorthand = false;
        let (own_v8, own_swc) = match &f.body {
            ast::ArrowFunctionBody::FunctionBody(b) => (has_use_strict(&b.directives, &b.statements), swc_use_strict(self.text, &b.directives, &b.statements)),
            _ => (false, false),
        };
        self.v8 = self.v8 || own_v8;
        if let Some(t) = &f.type_parameters {
            self.visit_ts_type_parameter_declaration(t);
        }
        self.parameter_list(&f.params, true, own_v8, f.span);
        self.visit_formal_parameters(&f.params);
        if let Some(t) = &f.return_type {
            self.visit_ts_type_annotation(t);
        }
        self.swc = self.swc || own_swc;
        self.visit_arrow_function_body(&f.body);
        self.restore(s);
    }

    fn visit_method_definition(&mut self, it: &ast::MethodDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.visit_property_key(&it.key);
        self.method = true;
        self.visit_function(&it.value, ScopeFlags::Function);
    }

    fn visit_object_method_property(&mut self, it: &ast::ObjectMethodProperty<'a>) {
        self.visit_property_key(&it.key);
        self.method = true;
        self.visit_function(&it.value, ScopeFlags::Function);
    }

    fn visit_formal_parameter(&mut self, it: &ast::FormalParameter<'a>) {
        if it.accessibility.is_some() || it.readonly || it.r#override {
            if self.kept && !self.ambient {
                self.refuse(it.span, "a parameter property (`constructor(public x: T)`)");
            } else {
                self.error(it.span, "a parameter property is only allowed in a constructor with a body (TypeScript and Node's type stripping reject it)".into());
            }
        }
        walk::walk_formal_parameter(self, it);
    }

    fn visit_class(&mut self, c: &ast::Class<'a>) {
        let s = self.save();
        if c.declare {
            self.kept = false;
        }
        self.visit_decorators(&c.decorators);
        if let Some(id) = &c.id {
            let name = id.name.as_str();
            if STRICT_RESERVED.contains(&name) || name == "eval" || name == "arguments" || (name == "await" && self.await_reserved()) {
                self.error(id.span, format!("a class cannot be named `{name}` (a class is strict mode code)"));
            } else if name == "await" && c.is_expression() {
                self.error(id.span, "a class expression cannot be named `await` (Node's type stripping does not parse it)".into());
            }
        }
        self.lexical = false;
        self.shorthand = false;
        self.v8 = true;
        self.swc = true;
        if let Some(t) = &c.type_parameters {
            self.visit_ts_type_parameter_declaration(t);
        }
        if let Some(h) = &c.heritage {
            self.visit_class_heritage(h);
        } else {
            for e in &c.body.body {
                let over = match e {
                    ast::ClassElement::MethodDefinition(m) => m.r#override.then_some(m.span),
                    ast::ClassElement::PropertyDefinition(p) => p.r#override.then_some(p.span),
                    ast::ClassElement::AccessorProperty(p) => p.r#override.then_some(p.span),
                    _ => None,
                };
                if let Some(span) = over {
                    self.error(span, "a member of a class without `extends` cannot be `override` (TypeScript and Node's type stripping reject it)".into());
                }
            }
        }
        let t = self.enter_type();
        self.visit_ts_class_implements_list(&c.implements);
        self.restore(t);
        self.visit_class_body(&c.body);
        self.restore(s);
    }

    fn visit_decorator(&mut self, it: &ast::Decorator<'a>) {
        if self.kept {
            self.refuse(it.span, "a decorator (V8 does not run decorators)");
        }
        walk::walk_decorator(self, it);
    }

    fn visit_accessor_property(&mut self, it: &ast::AccessorProperty<'a>) {
        if self.kept {
            self.refuse(it.span, "an `accessor` field (V8 does not run it)");
        }
        walk::walk_accessor_property(self, it);
    }

    fn visit_property_definition(&mut self, it: &ast::PropertyDefinition<'a>) {
        let s = self.save();
        if it.declare {
            self.kept = false;
        }
        walk::walk_property_definition(self, it);
        self.restore(s);
    }

    fn visit_ts_type_annotation(&mut self, it: &ast::TSTypeAnnotation<'a>) {
        let s = self.enter_type();
        walk::walk_ts_type_annotation(self, it);
        self.restore(s);
    }

    fn visit_ts_type(&mut self, it: &ast::TSType<'a>) {
        let s = self.enter_type();
        walk::walk_ts_type(self, it);
        self.restore(s);
    }

    fn visit_ts_type_parameter_instantiation(&mut self, it: &ast::TSTypeParameterInstantiation<'a>) {
        let s = self.enter_type();
        walk::walk_ts_type_parameter_instantiation(self, it);
        self.restore(s);
    }

    fn visit_ts_type_parameter(&mut self, it: &ast::TSTypeParameter<'a>) {
        // swc does not check a type parameter's name.
        let s = self.enter_type();
        if let Some(t) = &it.constraint {
            self.visit_ts_type(t);
        }
        if let Some(t) = &it.default {
            self.visit_ts_type(t);
        }
        self.restore(s);
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &ast::TSTypeAliasDeclaration<'a>) {
        let s = self.enter_type();
        if let Some(t) = &it.type_parameters {
            self.visit_ts_type_parameter_declaration(t);
        }
        self.visit_ts_type(&it.type_annotation);
        self.restore(s);
    }

    fn visit_ts_interface_declaration(&mut self, it: &ast::TSInterfaceDeclaration<'a>) {
        let s = self.enter_type();
        if let Some(t) = &it.type_parameters {
            self.visit_ts_type_parameter_declaration(t);
        }
        self.visit_ts_interface_heritages(&it.extends);
        self.visit_ts_interface_body(&it.body);
        self.restore(s);
    }

    fn visit_ts_class_implements(&mut self, it: &ast::TSClassImplements<'a>) {
        let s = self.enter_type();
        walk::walk_ts_class_implements(self, it);
        self.restore(s);
    }

    fn visit_ts_module_reference(&mut self, it: &ast::TSModuleReference<'a>) {
        let s = self.enter_type();
        walk::walk_ts_module_reference(self, it);
        self.restore(s);
    }

    fn visit_ts_enum_declaration(&mut self, it: &ast::TSEnumDeclaration<'a>) {
        if !it.declare && !self.ambient {
            self.refuse(it.span, "an enum");
        }
    }

    fn visit_ts_namespace_declaration(&mut self, it: &ast::TSNamespaceDeclaration<'a>) {
        let s = self.save();
        if it.kind == ast::TSNamespaceDeclarationKind::Module {
            self.refuse(it.span, "the `module` keyword for a namespace (`module N {}`; write `namespace N {}`)");
        }
        if it.declare {
            self.ambient = true;
        } else if !self.ambient {
            if !erased_namespace(it) {
                self.refuse(it.span, "a namespace that holds values");
            }
            // swc reads a namespace named with a reserved word as an
            // expression statement, and fails.
            let name = it.id.name.as_str();
            if self.swc && (STRICT_RESERVED.contains(&name) || name == "await") {
                let w = self.where_();
                self.error(it.id.span, format!("a namespace cannot be named `{name}` {w}"));
            }
        }
        self.kept = false;
        self.visit_ts_namespace_declaration_body(&it.body);
        self.restore(s);
    }

    fn visit_ts_external_module_declaration(&mut self, it: &ast::TSExternalModuleDeclaration<'a>) {
        let s = self.save();
        self.kept = false;
        self.ambient = true;
        walk::walk_ts_external_module_declaration(self, it);
        self.restore(s);
    }

    fn visit_ts_global_declaration(&mut self, it: &ast::TSGlobalDeclaration<'a>) {
        let s = self.save();
        self.kept = false;
        self.ambient = true;
        walk::walk_ts_global_declaration(self, it);
        self.restore(s);
    }

    fn visit_ts_import_equals_declaration(&mut self, it: &ast::TSImportEqualsDeclaration<'a>) {
        let s = self.save();
        if it.import_kind == ast::ImportOrExportKind::Type {
            self.kept = false;
        } else if !self.ambient {
            self.refuse(it.span, "`import x = ..` without `type`");
        }
        walk::walk_ts_import_equals_declaration(self, it);
        self.restore(s);
    }

    fn visit_ts_export_assignment(&mut self, it: &ast::TSExportAssignment<'a>) {
        if !self.ambient {
            self.refuse(it.span, "`export = ..`");
        }
        walk::walk_ts_export_assignment(self, it);
    }

    fn visit_ts_type_assertion(&mut self, it: &ast::TSTypeAssertion<'a>) {
        if self.kept {
            self.refuse(it.span, "an angle-bracket type assertion (`<T>x`; write `x as T`)");
        }
        walk::walk_ts_type_assertion(self, it);
    }

    fn visit_import_declaration(&mut self, it: &ast::ImportDeclaration<'a>) {
        let s = self.save();
        if it.import_kind == ast::ImportOrExportKind::Type {
            self.kept = false;
        }
        walk::walk_import_declaration(self, it);
        self.restore(s);
    }

    fn visit_import_specifier(&mut self, it: &ast::ImportSpecifier<'a>) {
        let s = self.save();
        if it.import_kind == ast::ImportOrExportKind::Type {
            self.kept = false;
        }
        // swc does not check the name of a type-only specifier without
        // `as` (`import type { yield } ..`, `import { type eval } ..`).
        if self.kept || it.imported.span() != it.local.span {
            self.visit_binding_identifier(&it.local);
        }
        self.restore(s);
    }

    /// The names in an export list are checked against the module's
    /// bindings (`module_early_errors`), not as references here.
    fn visit_export_specifier(&mut self, _it: &ast::ExportSpecifier<'a>) {}
}
