//! Syntax tree for `.zn` files.

use zoni_core::Span;

#[derive(Clone, Debug)]
pub struct File {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Struct(StructItem),
    Enum(EnumItem),
    Type(TypeAlias),
    Const(ConstItem),
    Fn(FnItem),
}

#[derive(Clone, Debug)]
pub struct StructItem {
    pub name: String,
    pub fields: Vec<(String, TypeExpr, Span)>,
    pub attrs: Vec<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumItem {
    pub name: String,
    pub variants: Vec<(String, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TypeAlias {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ConstItem {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeExpr {
    Named(String, Span),
    Unit(Span),
    Slice(Box<TypeExpr>, Span),
    Generic(String, Vec<TypeExpr>, Span),
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named(_, s) | TypeExpr::Unit(s) | TypeExpr::Slice(_, s) | TypeExpr::Generic(_, _, s) => *s,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub mutable_ref: bool,
    /// `name: &T` for a non-slice `T`: a read-only borrow.
    pub shared_ref: bool,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Clause {
    Requires(Expr),
    Ensures(Expr),
    Effects(Vec<(String, Option<Expr>, Span)>, Span),
    Allocations(u64, Span),
    PanicsNever(Span),
    /// `decreases e1, e2, ..`: a termination measure for recursion.
    Decreases(Vec<Expr>, Span),
}

#[derive(Clone, Debug)]
pub struct FnItem {
    pub name: String,
    pub public: bool,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub clauses: Vec<Clause>,
    pub body: Block,
    pub span: Span,
}

pub type Block = Vec<Stmt>;

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Let { name: String, mutable: bool, ty: Option<TypeExpr>, init: Expr },
    Assign { target: Expr, op: Option<BinOp>, value: Expr },
    If { cond: Expr, then_: Block, else_: Block },
    While { cond: Expr, inv: Vec<Expr>, dec: Vec<Expr>, body: Block },
    For { var: String, lo: Expr, hi: Expr, inv: Vec<Expr>, body: Block },
    Return(Option<Expr>),
    Break,
    Continue,
    Expr(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Implies,
    Iff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i128),
    Float(f64),
    Bool(bool),
    Unit,
    Name(String),
    /// `A.b` or `A::b`, where `A` may be a type, enum or local.
    Path(Box<Expr>, String),
    Call(Box<Expr>, Vec<Expr>),
    /// `e.m(args)`
    Method(Box<Expr>, String, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, TypeExpr),
    /// `&e` or `&mut e`.
    Ref(bool, Box<Expr>),
    StructLit(String, Vec<(String, Expr, Span)>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
}
