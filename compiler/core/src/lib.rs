//! Zoni Core: the shared semantic model that every frontend lowers into and
//! every backend consumes.
//!
//! Core is deliberately small. Each operation has a total, documented meaning
//! (see `docs/SPEC.md`): integer arithmetic is checked unless an intrinsic asks
//! for wrapping, indexing either traps or returns an `Option`, and floating
//! point follows IEEE 754 binary64 exactly. The reference interpreter in
//! `zoni-interp` is the executable definition of these rules.

pub mod check;
pub mod diag;
pub mod ir;
pub mod print;
pub mod span;
pub mod ty;

/// The call depth at which every engine (the interpreter, C, Rust and
/// Rattle) traps with "call depth limit exceeded". They must agree, or the
/// same program traps in one and returns in another.
pub const MAX_CALL_DEPTH: u32 = 2_000;

pub use diag::{Diagnostic, Severity};
pub use ir::*;
pub use span::{SourceFile, Span};
pub use ty::{IntTy, Ty};
