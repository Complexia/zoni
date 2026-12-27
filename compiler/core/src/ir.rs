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
    /// Writes elements of the byte array passed as this parameter (by
    /// index): `written_params`. Another parameter may be a view of the same
    /// memory; the effect names the one written through.
    Mutate(u32),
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
    /// A termination measure for recursion: integer or `f64` expressions
    /// over the parameters (contract semantics), compared lexicographically.
    /// Every call to a function in the same call-graph cycle must make it
    /// smaller, and it is a natural number (an `f64` one finite, integral
    /// and non-negative) where such a call happens.
    pub decreases: Vec<Expr>,
    /// The source states a termination measure (on the function or a loop),
    /// so termination is a requested guarantee. Implicit measures, such as a
    /// `.zn` `for` loop's, do not count.
    pub decreases_stated: bool,
    /// The last `implied` clauses of `ensures` were added by the frontend
    /// (for example "an error tag is a variant of its enum"), not written.
    pub implied: usize,
    /// `ensures` clauses that number lowering left out, since they had no
    /// exact restatement over the lowered types (see `zoni_codegen::restate`).
    pub unrestated: usize,
    /// A `requires` had no exact restatement, so the whole contract was left out.
    pub requires_unrestated: bool,
    /// The first `specialized` clauses of `requires` were added by number
    /// lowering: the ranges of parameters it specialized to the module's own
    /// calls (journal E31). A proof under them covers only those calls, and
    /// every caller's proof checks them at its calls. (A guarded clone's
    /// range, E26, is an ordinary `requires`.)
    pub specialized: usize,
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
    /// An effect as it is written in source and reports.
    pub fn effect_name(&self, e: &Effect) -> String {
        match e {
            Effect::Alloc => "alloc".into(),
            Effect::Panic => "panic".into(),
            Effect::Mutate(i) => format!("mutate({})", self.params.get(*i as usize).map_or("?", |&p| self.local(p).name.as_str())),
        }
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
    /// JavaScript's `slice[index] = value` on a byte array. Evaluates the
    /// three in order, then stores `value` if `index` is a valid integer
    /// index (as `JsIndex`: integral, in `[0, len)`, `-0` is 0); otherwise
    /// nothing happens. It never traps. `index` is an `f64` or any integer.
    ///
    /// A slice is a reference: every slice that views the stored element,
    /// under any name and in any caller, sees the new value. Two slices may
    /// overlap, and nothing in Core says otherwise. Only frontends whose
    /// language has those semantics emit it (`.zn` slices stay read-only).
    JsStore { slice: Expr, index: Expr, value: Expr },
    If { cond: Expr, then_: Block, else_: Block },
    /// `while cond { body; step }`. `continue` jumps to `step`; `break` leaves
    /// the loop. A `for (init; cond; update)` loop lowers to this form.
    /// `inv` are loop invariants: boolean clauses that hold each time the
    /// condition is about to be evaluated (contract semantics: mathematical
    /// integers). `dec` is a termination measure: integer or `f64` clauses,
    /// compared lexicographically, that every iteration makes smaller and
    /// that are natural numbers (an `f64` one finite, integral and
    /// non-negative) at the start of every iteration that goes back to the
    /// condition. Empty: termination is not claimed.
    While { cond: Expr, body: Block, step: Block, inv: Vec<Expr>, dec: Vec<Expr> },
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
    /// `(f64 | int) -> u8`. ECMAScript ToUint8: truncate toward zero, then
    /// modulo 256; NaN and the infinities give 0.
    JsToUint8,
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
            Intrinsic::JsToUint8 => "js_to_uint8",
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

/// Visit every statement in a block, nested ones included (before their
/// children).
pub fn walk_block_stmts<'a>(block: &'a Block, f: &mut dyn FnMut(&'a Stmt)) {
    for s in block {
        f(s);
        match &s.kind {
            StmtKind::If { then_, else_, .. } => {
                walk_block_stmts(then_, f);
                walk_block_stmts(else_, f);
            }
            StmtKind::While { body, step, .. } => {
                walk_block_stmts(body, f);
                walk_block_stmts(step, f);
            }
            _ => {}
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
        StmtKind::JsStore { slice, index, value } => {
            walk_expr(slice, f);
            walk_expr(index, f);
            walk_expr(value, f);
        }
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

/// One clause of a termination measure's value: an integer clause's
/// mathematical integer, or a `number` (`f64`) clause's IEEE value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeasureValue {
    Int(i128),
    F64(f64),
}

impl MeasureValue {
    /// A natural number: non-negative, and for an `f64` also finite and
    /// integral (`-0` is zero). NaN, the infinities and fractions are not.
    pub fn is_natural(self) -> bool {
        match self {
            MeasureValue::Int(v) => v >= 0,
            MeasureValue::F64(v) => v.is_finite() && v.trunc() == v && v >= 0.0,
        }
    }
}

/// Termination measures: `after` is lexicographically smaller than
/// `before`, and every component of `before` is a natural number (so the
/// measures form a well-founded order). Components are compared by value
/// (`-0` equals `+0`; NaN is never smaller or equal). Measures of different
/// lengths are never comparable.
pub fn measure_decreases(before: &[MeasureValue], after: &[MeasureValue]) -> bool {
    if before.len() != after.len() || before.is_empty() || !before.iter().all(|b| b.is_natural()) {
        return false;
    }
    for (a, b) in after.iter().zip(before) {
        match (a, b) {
            (MeasureValue::Int(x), MeasureValue::Int(y)) if x != y => return x < y,
            (MeasureValue::F64(x), MeasureValue::F64(y)) if x != y => return x < y,
            (MeasureValue::Int(_), MeasureValue::Int(_)) | (MeasureValue::F64(_), MeasureValue::F64(_)) => {}
            _ => return false,
        }
    }
    false
}

/// Functions whose every call returns or traps without looping: no loops,
/// no recursion, and the same for every function they call.
pub fn loop_free(m: &Module) -> Vec<bool> {
    let (_, cyclic) = call_sccs(m);
    let n = m.functions.len();
    let has_loop: Vec<bool> = m
        .functions
        .iter()
        .map(|f| {
            let mut l = false;
            walk_block_stmts(&f.body, &mut |s| l |= matches!(s.kind, StmtKind::While { .. }));
            l
        })
        .collect();
    let callees: Vec<Vec<usize>> = m
        .functions
        .iter()
        .map(|f| {
            let mut out = vec![];
            walk_block_exprs(&f.body, &mut |e| {
                if let ExprKind::Call(g, _) = e.kind {
                    out.push(g as usize);
                }
            });
            out
        })
        .collect();
    // Least fixpoint.
    let mut ok = vec![false; n];
    loop {
        let mut changed = false;
        for i in 0..n {
            if !ok[i] && !has_loop[i] && !cyclic[i] && callees[i].iter().all(|&g| ok[g]) {
                ok[i] = true;
                changed = true;
            }
        }
        if !changed {
            return ok;
        }
    }
}

/// The functions each function calls (not in clauses).
fn callee_lists(m: &Module) -> Vec<Vec<usize>> {
    m.functions
        .iter()
        .map(|f| {
            let mut out = vec![];
            walk_block_exprs(&f.body, &mut |e| {
                if let ExprKind::Call(g, _) = e.kind {
                    out.push(g as usize);
                }
            });
            out
        })
        .collect()
}

/// `direct`, closed over calls: also the functions that reach one.
fn close_over_calls(m: &Module, mut direct: Vec<bool>) -> Vec<bool> {
    let calls = callee_lists(m);
    loop {
        let mut changed = false;
        for i in 0..direct.len() {
            if !direct[i] && calls[i].iter().any(|&g| direct[g]) {
                direct[i] = true;
                changed = true;
            }
        }
        if !changed {
            return direct;
        }
    }
}

/// Functions whose call can execute a `JsStore`, their own or a callee's,
/// whatever it stores into.
pub fn stores(m: &Module) -> Vec<bool> {
    let direct = m
        .functions
        .iter()
        .map(|f| {
            let mut s = false;
            walk_block_stmts(&f.body, &mut |x| s |= matches!(x.kind, StmtKind::JsStore { .. }));
            s
        })
        .collect();
    close_over_calls(m, direct)
}

/// Functions whose call can store into a slice or copy one into a new
/// buffer: everything that changes which bytes memory holds.
pub fn touches_memory(m: &Module) -> Vec<bool> {
    let mut direct = stores(m);
    for (f, d) in m.functions.iter().zip(&mut direct) {
        walk_block_exprs(&f.body, &mut |e| *d |= matches!(e.kind, ExprKind::Intrinsic(Intrinsic::SliceToVec, _)));
    }
    close_over_calls(m, direct)
}

/// Whether a value of type `t` can hold a view of memory.
fn holds_view(m: &Module, t: &Ty) -> bool {
    match t {
        Ty::Slice(_) | Ty::Vec(_) => true,
        Ty::Option(t) => holds_view(m, t),
        Ty::Struct(id) => m.structs.get(*id as usize).is_some_and(|s| s.fields.iter().any(|(_, t)| holds_view(m, t))),
        _ => false,
    }
}

/// The parameters (by index) of `f` whose memory each local may view, over
/// every assignment in the function (flow-insensitive), so an
/// over-approximation. A parameter that was itself passed an overlapping
/// view is not known here.
pub fn view_roots(m: &Module, f: &Function) -> Vec<std::collections::BTreeSet<usize>> {
    let mut roots = vec![std::collections::BTreeSet::new(); f.locals.len()];
    for (i, &p) in f.params.iter().enumerate() {
        roots[p as usize].insert(i);
    }
    loop {
        let before = roots.clone();
        walk_block_stmts(&f.body, &mut |s| {
            if let StmtKind::Let { var, init: e } | StmtKind::Assign { var, value: e } | StmtKind::AssignField { var, value: e, .. } = &s.kind {
                let r = expr_roots(m, e, &roots);
                roots[*var as usize].extend(r);
            }
        });
        walk_block_exprs(&f.body, &mut |x| {
            if let ExprKind::Let(var, e, _) = &x.kind {
                let r = expr_roots(m, e, &roots);
                roots[*var as usize].extend(r);
            }
        });
        if roots == before {
            return roots;
        }
    }
}

/// The parameters whose memory the value of `e` may view, given the
/// locals' (`view_roots`).
pub fn expr_roots(m: &Module, e: &Expr, roots: &[std::collections::BTreeSet<usize>]) -> std::collections::BTreeSet<usize> {
    if !holds_view(m, &e.ty) {
        return Default::default();
    }
    match &e.kind {
        ExprKind::Var(v) | ExprKind::Old(v) => roots[*v as usize].clone(),
        // A copy: new memory.
        ExprKind::Intrinsic(Intrinsic::SliceToVec, _) => Default::default(),
        ExprKind::Let(_, _, b) => expr_roots(m, b, roots),
        // Anything else that holds a view got it from its operands (for a
        // call, from its arguments).
        _ => e.children().into_iter().flat_map(|c| expr_roots(m, c, roots)).collect(),
    }
}

/// For each function, the parameters (by index) whose memory a call may
/// write, directly or through callees.
pub fn written_params(m: &Module) -> Vec<std::collections::BTreeSet<usize>> {
    let roots: Vec<_> = m.functions.iter().map(|f| view_roots(m, f)).collect();
    let mut out = vec![std::collections::BTreeSet::new(); m.functions.len()];
    loop {
        let before = out.clone();
        for (i, f) in m.functions.iter().enumerate() {
            let mut add = std::collections::BTreeSet::new();
            walk_block_stmts(&f.body, &mut |s| {
                if let StmtKind::JsStore { slice, .. } = &s.kind {
                    add.extend(expr_roots(m, slice, &roots[i]));
                }
            });
            walk_block_exprs(&f.body, &mut |e| {
                if let ExprKind::Call(g, args) = &e.kind {
                    for &j in &before[*g as usize] {
                        if let Some(a) = args.get(j) {
                            add.extend(expr_roots(m, a, &roots[i]));
                        }
                    }
                }
            });
            out[i].extend(add);
        }
        if out == before {
            return out;
        }
    }
}

/// The call graph's strongly connected components: for each function, the
/// id of its component, and whether that component is a cycle (a function
/// that calls itself, or several that call one another). Calls inside
/// contract clauses and invariants are not part of execution and are not
/// counted.
pub fn call_sccs(m: &Module) -> (Vec<usize>, Vec<bool>) {
    let n = m.functions.len();
    let callees: Vec<Vec<usize>> = m
        .functions
        .iter()
        .map(|f| {
            let mut out = vec![];
            walk_block_exprs(&f.body, &mut |e| {
                if let ExprKind::Call(g, _) = e.kind {
                    out.push(g as usize);
                }
            });
            out
        })
        .collect();
    // Tarjan's algorithm, iteratively.
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on = vec![false; n];
    let mut stack = vec![];
    let mut comp = vec![usize::MAX; n];
    let mut ncomp = 0;
    let mut next = 0;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on[root] = true;
        while let Some(&mut (v, ref mut k)) = work.last_mut() {
            if *k < callees[v].len() {
                let w = callees[v][*k];
                *k += 1;
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on[w] = true;
                    work.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
            } else {
                work.pop();
                if let Some(&(u, _)) = work.last() {
                    low[u] = low[u].min(low[v]);
                }
                if low[v] == index[v] {
                    loop {
                        let w = stack.pop().unwrap();
                        on[w] = false;
                        comp[w] = ncomp;
                        if w == v {
                            break;
                        }
                    }
                    ncomp += 1;
                }
            }
        }
    }
    let mut size = vec![0; ncomp];
    for &c in &comp {
        size[c] += 1;
    }
    let cyclic = (0..n).map(|i| size[comp[i]] > 1 || callees[i].contains(&i)).collect();
    (comp, cyclic)
}

#[cfg(test)]
mod scc_tests {
    use super::*;

    fn module(calls: &[&[u32]]) -> Module {
        let span = crate::Span::default();
        let functions = calls
            .iter()
            .enumerate()
            .map(|(i, cs)| Function {
                name: format!("f{i}"),
                params: vec![],
                modes: vec![],
                ret: crate::Ty::Unit,
                locals: vec![],
                body: cs.iter().map(|&g| Stmt { kind: StmtKind::Expr(Expr::new(ExprKind::Call(g, vec![]), crate::Ty::Unit, span)), span }).collect(),
                contract: Contract::default(),
                origin: Origin::Zoni,
                exported: false,
                span,
            })
            .collect();
        Module { functions, ..Default::default() }
    }

    #[test]
    fn components_and_cycles() {
        // 0 -> 1 -> 2 -> 1, 3 -> 3, 4 -> 0
        let m = module(&[&[1], &[2], &[1], &[3], &[0]]);
        let (comp, cyclic) = call_sccs(&m);
        assert_eq!(comp[1], comp[2]);
        assert_ne!(comp[0], comp[1]);
        assert_ne!(comp[4], comp[0]);
        assert_eq!(cyclic, vec![false, true, true, true, false]);
    }
}

#[cfg(test)]
mod measure_tests {
    use super::MeasureValue::{F64, Int};
    use super::*;

    #[test]
    fn integer_measures() {
        assert!(measure_decreases(&[Int(3)], &[Int(2)]));
        assert!(measure_decreases(&[Int(0)], &[Int(-1)]), "the value after may be negative");
        assert!(!measure_decreases(&[Int(-1)], &[Int(-2)]), "the value before may not");
        assert!(!measure_decreases(&[Int(2)], &[Int(2)]));
        assert!(measure_decreases(&[Int(1), Int(0)], &[Int(0), Int(10)]));
        assert!(!measure_decreases(&[], &[]));
        assert!(!measure_decreases(&[Int(1)], &[Int(0), Int(0)]));
    }

    #[test]
    fn number_measures() {
        assert!(measure_decreases(&[F64(3.0)], &[F64(2.0)]));
        assert!(measure_decreases(&[F64(-0.0)], &[F64(-1.0)]), "-0 is zero");
        assert!(measure_decreases(&[F64(1.0)], &[F64(0.5)]), "only the value before must be a natural number");
        assert!(measure_decreases(&[F64(1e300)], &[F64(0.0)]), "every finite integral double is an integer");
        for bad in [0.5, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(!measure_decreases(&[F64(bad)], &[F64(-2.0)]), "{bad} is not a natural number");
        }
        assert!(!measure_decreases(&[F64(2.0)], &[F64(f64::NAN)]), "NaN is not smaller");
        assert!(!measure_decreases(&[F64(0.0), F64(1.0)], &[F64(-0.0), F64(1.0)]), "-0 equals +0");
        assert!(measure_decreases(&[F64(0.0), F64(1.0)], &[F64(-0.0), F64(0.0)]));
        // 2^53 + 4 - 1 rounds back to 2^53 + 4.
        let big = 9007199254740996.0;
        assert!(!measure_decreases(&[F64(big)], &[F64(big - 1.0)]));
        assert!(!measure_decreases(&[Int(1)], &[F64(0.0)]), "clauses of different types never compare");
    }
}
