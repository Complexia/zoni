use std::fmt;

/// Fixed-width integer types. `Usize` is 64 bits wide on every supported target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IntTy {
    U8,
    U16,
    U32,
    U64,
    Usize,
    I8,
    I16,
    I32,
    I64,
}

impl IntTy {
    pub fn bits(self) -> u32 {
        match self {
            IntTy::U8 | IntTy::I8 => 8,
            IntTy::U16 | IntTy::I16 => 16,
            IntTy::U32 | IntTy::I32 => 32,
            IntTy::U64 | IntTy::Usize | IntTy::I64 => 64,
        }
    }
    pub fn signed(self) -> bool {
        matches!(self, IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64)
    }
    pub fn min_value(self) -> i128 {
        if self.signed() { -(1i128 << (self.bits() - 1)) } else { 0 }
    }
    pub fn max_value(self) -> i128 {
        if self.signed() { (1i128 << (self.bits() - 1)) - 1 } else { (1i128 << self.bits()) - 1 }
    }
    pub fn contains(self, v: i128) -> bool {
        v >= self.min_value() && v <= self.max_value()
    }
    /// Reduce an arbitrary integer modulo 2^bits into this type's range.
    pub fn wrap(self, v: i128) -> i128 {
        let bits = self.bits();
        let m = 1i128 << bits;
        let r = v.rem_euclid(m);
        if self.signed() && r > self.max_value() { r - m } else { r }
    }
    pub fn name(self) -> &'static str {
        match self {
            IntTy::U8 => "u8",
            IntTy::U16 => "u16",
            IntTy::U32 => "u32",
            IntTy::U64 => "u64",
            IntTy::Usize => "usize",
            IntTy::I8 => "i8",
            IntTy::I16 => "i16",
            IntTy::I32 => "i32",
            IntTy::I64 => "i64",
        }
    }
    pub fn from_name(s: &str) -> Option<IntTy> {
        Some(match s {
            "u8" => IntTy::U8,
            "u16" => IntTy::U16,
            "u32" => IntTy::U32,
            "u64" => IntTy::U64,
            "usize" => IntTy::Usize,
            "i8" => IntTy::I8,
            "i16" => IntTy::I16,
            "i32" => IntTy::I32,
            "i64" => IntTy::I64,
            _ => return None,
        })
    }
    pub const ALL: [IntTy; 9] = [
        IntTy::U8,
        IntTy::U16,
        IntTy::U32,
        IntTy::U64,
        IntTy::Usize,
        IntTy::I8,
        IntTy::I16,
        IntTy::I32,
        IntTy::I64,
    ];
}

/// Core types.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Unit,
    Bool,
    Int(IntTy),
    /// IEEE 754 binary64. TypeScript's `number`.
    F64,
    /// A borrowed, read-only view of contiguous elements (`&[T]`).
    Slice(Box<Ty>),
    Option(Box<Ty>),
    /// An owned, heap-allocated buffer. Creating one is an allocation effect.
    Vec(Box<Ty>),
    /// A user-defined record, by index into `Module::structs`.
    Struct(u32),
}

impl Ty {
    pub fn slice(t: Ty) -> Ty {
        Ty::Slice(Box::new(t))
    }
    pub fn option(t: Ty) -> Ty {
        Ty::Option(Box::new(t))
    }
    pub fn as_int(&self) -> Option<IntTy> {
        if let Ty::Int(i) = self { Some(*i) } else { None }
    }
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Int(_))
    }
    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Int(_) | Ty::F64)
    }
    /// Types whose values can be duplicated freely.
    pub fn is_copy(&self) -> bool {
        match self {
            Ty::Unit | Ty::Bool | Ty::Int(_) | Ty::F64 | Ty::Slice(_) => true,
            Ty::Option(t) => t.is_copy(),
            Ty::Vec(_) | Ty::Struct(_) => false,
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Unit => write!(f, "()"),
            Ty::Bool => write!(f, "bool"),
            Ty::Int(i) => write!(f, "{}", i.name()),
            Ty::F64 => write!(f, "f64"),
            Ty::Slice(t) => write!(f, "&[{t}]"),
            Ty::Option(t) => write!(f, "Option<{t}>"),
            Ty::Vec(t) => write!(f, "Vec<{t}>"),
            Ty::Struct(i) => write!(f, "struct#{i}"),
        }
    }
}
