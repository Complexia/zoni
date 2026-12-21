/// Stable diagnostic codes for the TypeScript frontend. `docs/DIAGNOSTICS.md`
/// describes each one.
pub mod codes {
    pub const PARSE: &str = "ZT0001";
    pub const UNSUPPORTED: &str = "ZT0101";
    pub const MISSING_TYPE: &str = "ZT0102";
    pub const UNINITIALIZED: &str = "ZT0103";
    pub const DUPLICATE: &str = "ZT0104";
    pub const LOOSE_EQUALITY: &str = "ZT0105";
    pub const NO_ENTRY: &str = "ZT0106";
    pub const UNKNOWN_NAME: &str = "ZT0201";
    pub const CALLS_NON_NATIVE: &str = "ZT0202";
    pub const TDZ: &str = "ZT0203";
    pub const CONST_ASSIGN: &str = "ZT0204";
    pub const ARITY: &str = "ZT0205";
    pub const TYPE: &str = "ZT0301";
    pub const MAYBE_UNDEFINED: &str = "ZT0302";
    pub const MISSING_RETURN: &str = "ZT0303";
    pub const CONTRACT: &str = "ZT0401";
}
