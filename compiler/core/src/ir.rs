//! The Core intermediate representation: a typed, structured (not CFG)
//! language of functions, statements and expressions.

use crate::span::Span;
use crate::ty::{IntTy, Ty};

pub type VarId = u32;
pub type FnId = u32;

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub name: String,
    pub structs: Vec<StructDef>,
    pub functions: Vec<Function>,
    /// For functions returning `Result<(), E>` (lowered to `Option<u32>`):
    /// the variant names of `E`, so tools can show `Err(Variant)`.
    pub result_errors: Vec<(String, Vec<String>)>,
}

impl Module {
    pub fn function(&self, name: &str) -> Option<(FnId, &Function)> {
        self.functions.iter().enumerate().find(|(_, f)| f.name == name).map(|(i, f)| (i as FnId, f))
    }
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
    pub span: Span,
}

/// Where a Core function came from, for diagnostics and evidence reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    TypeScript,
    Zoni,
    Synthetic,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    pub mutable: bool,
    pub span: Span,
}

/// Observable effects. A function's inferred effect set is the union over
/// its body and callees. See `zoni-verify` for the checker.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Effect {
    /// Heap allocation.
    Alloc,
    /// A trap (checked arithmetic, bounds, unwrap) is reachable.
    Panic,
}

#[derive(Clone, Debug, Default)]
pub struct Contract {
    /// Boolean preconditions over the parameters.
    pub requires: Vec<Expr>,
    /// Boolean postconditions over the parameters (final values; `Old` for
    /// entry values) and `ExprKind::Result`. Integer arithmetic in contract
    /// clauses is mathematical: it never overflows.
    pub ensures: Vec<Expr>,
    /// Declared effect set. `None` means unconstrained.
    pub effects: Option<Vec<Effect>>,
    /// Declared upper bound on heap allocations per call.
    pub allocations: Option<u64>,
    /// The function promises that no trap is reachable.
    pub panics_never: bool,
    /// The last `implied` clauses of `ensures` were added by the frontend
    /// (for example "an error tag is a variant of its enum"), not written.
    pub implied: usize,
    /// `ensures` clauses that number lowering left out, since they had no
    /// exact restatement over the lowered types (see `zoni_codegen::restate`).
    pub unrestated: usize,
    /// A `requires` had no exact restatement, so the whole contract was left out.
    pub requires_unrestated: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub params: Vec<VarId>,
    /// How each parameter is passed. `InOut` parameters model exclusive
    /// borrows (`&mut T`): the callee works on a copy, and the caller's place
    /// receives the final value when the call returns. With exclusive
    /// borrows this is indistinguishable from passing a pointer.
    pub modes: Vec<ParamMode>,
    pub ret: Ty,
    pub locals: Vec<Local>,
    pub body: Block,
    pub contract: Contract,
    pub origin: Origin,
    pub exported: bool,
    pub span: Span,
}

impl Function {
    pub fn local(&self, v: VarId) -> &Local {
        &self.locals[v as usize]
    }
    pub fn param_tys(&self) -> Vec<Ty> {
        self.params.iter().map(|&p| self.locals[p as usize].ty.clone()).collect()
    }
    pub fn mode(&self, i: usize) -> ParamMode {
        self.modes.get(i).copied().unwrap_or(ParamMode::Value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamMode {
    Value,
    InOut,
}

pub type Block = Vec<Stmt>;

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    /// Introduce a local. Each `VarId` is bound exactly once.
    Let { var: VarId, init: Expr },
    Assign { var: VarId, value: Expr },
    /// `var.f.g = value` on a mutable struct local.
    AssignField { var: VarId, path: Vec<u32>, value: Expr },
    If { cond: Expr, then_: Block, else_: Block },
    /// `while cond { body; step }`. `continue` jumps to `step`; `break` leaves
    /// the loop. A `for (init; cond; update)` loop lowers to this form.
    /// `inv` are loop invariants: boolean clauses that hold each time the
    /// condition is about to be evaluated (contract semantics: mathematical
    /// integers).
    While { cond: Expr, body: Block, step: Block, inv: Vec<Expr> },
    Break,
    Continue,
    Return(Option<Expr>),
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lit {
    Unit,
    Bool(bool),
    /// An integer literal of the expression's integer type.
    Int(i128),
    F64(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnOp {
    /// Integer negation is checked. Float negation flips the sign bit.
    Neg,
    /// Boolean not.
    Not,
    /// Bitwise complement on integers.
    BitNot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    // Arithmetic. On integers: checked (trap on overflow, division by zero).
    // On f64: IEEE 754, `Rem` is fmod (the sign follows the dividend).
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    // Bitwise, integers only. Shifts trap if the amount is >= the bit width.
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    // Comparisons produce `bool`. On f64 they follow IEEE (NaN is unordered).
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    // Short-circuit boolean operators.
    And,
    Or,
}

impl BinOp {
    pub fn is_comparison(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }
    pub fn is_logic(self) -> bool {
        matches!(self, BinOp::And | BinOp::Or)
    }
    pub fn is_bitwise(self) -> bool {
        matches!(self, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr)
    }
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
        }
    }
}

/// Operations with a fixed signature and documented meaning. Frontends use
/// these to express source-language semantics precisely; optimizations may
/// replace them with cheaper forms only when a proven fact allows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Intrinsic {
    /// `(&[T], f64) -> Option<T>`. JavaScript integer-indexed element get: the
    /// index must be an integral, non-negative number below the length
    /// (`-0` reads element 0); anything else yields `None` (`undefined`).
    JsIndex,
    /// `(Option<int>) -> f64`. JavaScript `ToNumber` of `number | undefined`
    /// where the number came from an integer: `None` gives NaN.
    JsToNumber,
    /// `(f64) -> i32`. ECMAScript ToInt32.
    JsToInt32,
    /// `(f64) -> u32`. ECMAScript ToUint32.
    JsToUint32,
    /// `(int, int) -> int`. Two's complement wrapping arithmetic.
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    /// `(int, u32) -> int`. Shift by `amount mod bits`.
    WrappingShl,
    WrappingShr,
    /// `(int, int) -> int`. Saturating arithmetic.
    SaturatingAdd,
    SaturatingSub,
    /// `(Option<T>) -> bool`.
    IsSome,
    /// `(Option<T>) -> T`. Traps on `None`.
    Unwrap,
    /// `(Option<T>, T) -> T`.
    UnwrapOr,
    /// `(&[T]) -> Vec<T>`. Copies the elements into a new heap buffer.
    /// This is an allocation.
    SliceToVec,
    /// `(&Vec<T>) -> &[T]`. Borrows an owned buffer as a view. No copy.
    VecAsSlice,
    /// `(&[T], usize, usize) -> &[T]`. Sub-view `[lo, hi)`. Traps unless
    /// `lo <= hi <= len`. No copy.
    SubSlice,
    /// `(&[T], f64, f64) -> &[T]`. JavaScript `subarray(begin, end)` with
    /// relative-index clamping. No copy.
    JsSubarray,
    /// `(u8) -> u8`. ASCII lowercase: maps `A`..=`Z` to `a`..=`z`.
    AsciiLower,
    /// `(f64) -> f64`. `Math.floor`.
    F64Floor,
    /// `(f64) -> f64`. `Math.trunc`.
    F64Trunc,
    /// `(f64) -> f64`. `Math.abs`.
    F64Abs,
    /// `(f64, f64) -> f64`. `Math.min` / `Math.max` (NaN-propagating, -0 < +0).
    F64Min,
    F64Max,
}

impl Intrinsic {
    pub fn name(self) -> &'static str {
        match self {
            Intrinsic::JsIndex => "js_index",
            Intrinsic::JsToNumber => "js_to_number",
            Intrinsic::JsToInt32 => "js_to_int32",
            Intrinsic::JsToUint32 => "js_to_uint32",
            Intrinsic::WrappingAdd => "wrapping_add",
            Intrinsic::WrappingSub => "wrapping_sub",
            Intrinsic::WrappingMul => "wrapping_mul",
            Intrinsic::WrappingShl => "wrapping_shl",
            Intrinsic::WrappingShr => "wrapping_shr",
            Intrinsic::SaturatingAdd => "saturating_add",
            Intrinsic::SaturatingSub => "saturating_sub",
            Intrinsic::IsSome => "is_some",
            Intrinsic::Unwrap => "unwrap",
            Intrinsic::UnwrapOr => "unwrap_or",
            Intrinsic::SliceToVec => "to_vec",
            Intrinsic::VecAsSlice => "as_slice",
            Intrinsic::SubSlice => "subslice",
            Intrinsic::JsSubarray => "js_subarray",
            Intrinsic::AsciiLower => "ascii_lower",
            Intrinsic::F64Floor => "f64_floor",
            Intrinsic::F64Trunc => "f64_trunc",
            Intrinsic::F64Abs => "f64_abs",
            Intrinsic::F64Min => "f64_min",
            Intrinsic::F64Max => "f64_max",
        }
    }
    /// Does evaluating this intrinsic allocate?
    pub fn allocates(self) -> bool {
        matches!(self, Intrinsic::SliceToVec)
    }
    /// Can this intrinsic trap for some argument?
    pub fn may_trap(self) -> bool {
        matches!(self, Intrinsic::Unwrap | Intrinsic::SubSlice)
    }
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Lit(Lit),
    Var(VarId),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `if c { a } else { b }` as an expression.
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(FnId, Vec<Expr>),
    /// Slice length, as `usize`.
    Len(Box<Expr>),
    /// `slice[usize]`. Traps when out of bounds.
    Index(Box<Expr>, Box<Expr>),
    /// `slice.get(usize)`: `Option<T>`.
    Get(Box<Expr>, Box<Expr>),
    /// Numeric conversion to the expression's type.
    /// int -> int: traps unless the value fits.
    /// int -> f64: rounds to nearest (exact for |v| <= 2^53).
    /// f64 -> int: traps unless the value is integral and fits.
    Cast(Box<Expr>),
    Some(Box<Expr>),
    None,
    Intrinsic(Intrinsic, Vec<Expr>),
    StructLit(u32, Vec<Expr>),
    /// `{ let var = init; body }`: bind a local for the scope of `body`.
    Let(VarId, Box<Expr>, Box<Expr>),
    Field(Box<Expr>, u32),
    /// The return value, in `ensures` clauses only.
    Result,
    /// The value of a parameter on entry, in `ensures` clauses only.
    Old(VarId),
}

impl Expr {
    pub fn new(kind: ExprKind, ty: Ty, span: Span) -> Expr {
        Expr { kind, ty, span }
    }
    pub fn lit_bool(b: bool, span: Span) -> Expr {
        Expr::new(ExprKind::Lit(Lit::Bool(b)), Ty::Bool, span)
    }
    pub fn lit_int(v: i128, t: IntTy, span: Span) -> Expr {
        Expr::new(ExprKind::Lit(Lit::Int(v)), Ty::Int(t), span)
    }
    pub fn lit_f64(v: f64, span: Span) -> Expr {
        Expr::new(ExprKind::Lit(Lit::F64(v)), Ty::F64, span)
    }
    pub fn var(v: VarId, ty: Ty, span: Span) -> Expr {
        Expr::new(ExprKind::Var(v), ty, span)
    }
    pub fn binary(op: BinOp, a: Expr, b: Expr, ty: Ty, span: Span) -> Expr {
        Expr::new(ExprKind::Binary(op, Box::new(a), Box::new(b)), ty, span)
    }
    pub fn intrinsic(i: Intrinsic, args: Vec<Expr>, ty: Ty, span: Span) -> Expr {
        Expr::new(ExprKind::Intrinsic(i, args), ty, span)
    }
    pub fn cast(e: Expr, ty: Ty, span: Span) -> Expr {
        Expr::new(ExprKind::Cast(Box::new(e)), ty, span)
    }

    /// Visit direct children.
    pub fn children(&self) -> Vec<&Expr> {
        match &self.kind {
            ExprKind::Lit(_) | ExprKind::Var(_) | ExprKind::None | ExprKind::Result | ExprKind::Old(_) => {
                vec![]
            }
            ExprKind::Unary(_, a)
            | ExprKind::Len(a)
            | ExprKind::Cast(a)
            | ExprKind::Some(a)
            | ExprKind::Field(a, _) => vec![a],
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) | ExprKind::Get(a, b) | ExprKind::Let(_, a, b) => {
                vec![a, b]
            }
            ExprKind::Cond(a, b, c) => vec![a, b, c],
            ExprKind::Call(_, args) | ExprKind::Intrinsic(_, args) | ExprKind::StructLit(_, args) => {
                args.iter().collect()
            }
        }
    }
}

/// Walk every expression in a block, in evaluation order.
pub fn walk_block_exprs<'a>(block: &'a Block, f: &mut dyn FnMut(&'a Expr)) {
    for s in block {
        walk_stmt_exprs(s, f);
    }
}

pub fn walk_stmt_exprs<'a>(s: &'a Stmt, f: &mut dyn FnMut(&'a Expr)) {
    match &s.kind {
        StmtKind::Let { init: e, .. }
        | StmtKind::Assign { value: e, .. }
        | StmtKind::AssignField { value: e, .. }
        | StmtKind::Expr(e) => walk_expr(e, f),
        StmtKind::Return(Some(e)) => walk_expr(e, f),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        StmtKind::If { cond, then_, else_ } => {
            walk_expr(cond, f);
            walk_block_exprs(then_, f);
            walk_block_exprs(else_, f);
        }
        StmtKind::While { cond, body, step, .. } => {
            walk_expr(cond, f);
            walk_block_exprs(body, f);
            walk_block_exprs(step, f);
        }
    }
}

pub fn walk_expr<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    f(e);
    for c in e.children() {
        walk_expr(c, f);
    }
}
