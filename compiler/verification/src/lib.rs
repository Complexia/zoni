//! Verification for Zoni Core: effect and resource budgets, contracts, and
//! the per-function evidence report.
//!
//! Every claim in a report has a status: proved (by a named analysis or
//! prover), checked at run time, tested, assumed, or unknown.

pub mod effects;
pub mod evidence;
pub mod report;
