//! The `.zn` frontend.
//!
//! `.zn` is a small systems language for code agents maintain: Rust-like
//! syntax, checked integer arithmetic, structs, C-like enums, slices,
//! exclusive `&mut` borrows and contracts (`requires`, `ensures`,
//! `effects`, `allocations`, `panics never`) written next to the signature.
//! It lowers to the same Core IR as Zoni TypeScript.

pub mod ast;
pub mod lexer;
pub mod lower;
pub mod parser;

use zoni_core::{Diagnostic, Module, SourceFile};

pub struct Lowered {
    pub module: Module,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(src: &str) -> Result<ast::File, Diagnostic> {
    let toks = lexer::lex(src).map_err(|(s, m)| Diagnostic::error("ZN0001", s, m))?;
    parser::Parser::new(toks).file().map_err(|(s, m)| Diagnostic::error("ZN0001", s, m))
}

pub fn lower(src: &SourceFile) -> Lowered {
    let file = match parse(&src.text) {
        Ok(f) => f,
        Err(d) => return Lowered { module: Module::default(), diagnostics: vec![d] },
    };
    let (module, mut diagnostics) = lower::lower_file(&file);
    if !diagnostics.iter().any(|d| d.is_error()) {
        // Anything Core still rejects is a frontend bug; report it.
        diagnostics.extend(zoni_core::check::check_module(&module));
    }
    let name = std::path::Path::new(&src.name).file_stem().and_then(|s| s.to_str()).unwrap_or("zn").to_string();
    Lowered { module: Module { name, ..module }, diagnostics }
}
