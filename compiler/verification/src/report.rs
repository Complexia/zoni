//! Evidence reports: what was established about each native function, and
//! by what.

use zoni_codegen::numbers;
use zoni_core::diag::json_str;
use zoni_core::ir::*;

use crate::effects::{Bound, FnEffects};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Proved,
    Checked,
    Tested,
    Assumed,
    Unknown,
    Violated,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Proved => "proved",
            Status::Checked => "checked at run time",
            Status::Tested => "tested",
            Status::Assumed => "assumed",
            Status::Unknown => "unknown",
            Status::Violated => "VIOLATED",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Claim {
    pub property: String,
    pub value: String,
    pub status: Status,
    pub by: String,
}

#[derive(Clone, Debug)]
pub struct FunctionEvidence {
    pub name: String,
    pub claims: Vec<Claim>,
}

/// What an SMT proof established for one function (see `zoni-prove`).
#[derive(Clone, Debug)]
pub struct ProofSummary {
    pub name: String,
    /// `Some(true)`: no trap is reachable from this function, including
    /// through its callees, given its `requires`.
    pub no_traps: Option<bool>,
    pub contract_proved: usize,
    pub contract_total: usize,
    pub contract_refuted: usize,
    pub unsupported: Option<String>,
    pub vacuous: bool,
}

pub fn build(m: &Module, fx: &[FnEffects], lowering: &numbers::Report, violations: &[String]) -> Vec<FunctionEvidence> {
    build_with(m, fx, lowering, violations, &[])
}

pub fn build_with(m: &Module, fx: &[FnEffects], lowering: &numbers::Report, violations: &[String], proofs: &[ProofSummary]) -> Vec<FunctionEvidence> {
    let mut out = vec![];
    for (f, e) in m.functions.iter().zip(fx) {
        let mut claims = vec![];
        let proof = proofs.iter().find(|p| p.name == f.name);
        let no_traps = proof.and_then(|p| p.no_traps) == Some(true);
        let violated = |what: &str| violations.iter().any(|v| v == &format!("{}:{what}", f.name));
        let effs: Vec<&str> = e
            .effects()
            .iter()
            .filter(|x| !(no_traps && **x == Effect::Panic))
            .map(|x| match x {
                Effect::Alloc => "alloc",
                Effect::Panic => "panic",
            })
            .collect();
        let mut shown: Vec<String> = effs.iter().map(|s| s.to_string()).collect();
        // In-out parameters: the frontend checks writes against `mutate(..)`.
        for (i, &p) in f.params.iter().enumerate() {
            if f.mode(i) == ParamMode::InOut {
                shown.push(format!("mutate({})", f.locals[p as usize].name));
            }
        }
        let declared = f.contract.effects.as_ref();
        let undeclared: Vec<&str> = match declared {
            Some(d) => e
                .effects()
                .iter()
                .filter(|x| !d.contains(x) && !(no_traps && **x == Effect::Panic))
                .map(|x| if *x == Effect::Alloc { "alloc" } else { "panic" })
                .collect(),
            None => vec![],
        };
        claims.push(Claim {
            property: "effects".into(),
            value: if shown.is_empty() { "none".into() } else { shown.join(", ") },
            status: if violated("effects") || !undeclared.is_empty() { Status::Violated } else { Status::Proved },
            by: if !undeclared.is_empty() {
                format!("call-graph effect inference: `{}` is not in the declared effects", undeclared.join("`, `"))
            } else if no_traps && e.panic.is_some() {
                "call-graph effect inference + SMT proof of trap freedom".into()
            } else if declared.is_some() {
                "call-graph effect inference, checked against the declared effects".into()
            } else {
                "call-graph effect inference (no effects declared)".into()
            },
        });
        claims.push(Claim {
            property: "heap allocations per call".into(),
            value: e.alloc_bound.describe(),
            status: if violated("allocations") {
                Status::Violated
            } else if e.alloc_bound == Bound::Unbounded {
                Status::Unknown
            } else {
                Status::Proved
            },
            by: "structural allocation bound".into(),
        });
        if no_traps && e.panic.is_some() {
            claims.push(Claim {
                property: "reachable traps".into(),
                value: "none".into(),
                status: Status::Proved,
                by: "SMT proof of every trap site (Z3)".into(),
            });
        } else {
        claims.push(Claim {
            property: "reachable traps".into(),
            value: if e.panic.is_some() { "possible".into() } else { "none".into() },
            status: if violated("panics") { Status::Violated } else { Status::Proved },
            by: if e.discharged.is_empty() {
                "trap-site analysis".into()
            } else {
                format!("trap-site analysis ({} guarded unwraps)", e.discharged.len())
            },
        });
        }
        if let Some(lr) = lowering.functions.iter().find(|r| r.name == f.name) {
            let total = lr.bounds_proved + lr.bounds_checked;
            if total > 0 {
                claims.push(Claim {
                    property: "element reads in bounds".into(),
                    value: format!("{} of {total}", lr.bounds_proved),
                    status: if lr.bounds_checked == 0 { Status::Proved } else { Status::Checked },
                    by: "interval analysis (zoni-codegen)".into(),
                });
            }
            if let Some(r) = lr.return_range {
                if r.lo <= r.hi {
                    claims.push(Claim {
                        property: "result is an exact integer".into(),
                        value: format!("in [{}, {}]", r.lo, r.hi),
                        status: Status::Proved,
                        by: "interval analysis (zoni-codegen)".into(),
                    });
                }
            }
            if !lr.retyped_locals.is_empty() {
                claims.push(Claim {
                    property: "locals lowered to i64".into(),
                    value: lr.retyped_locals.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "),
                    status: Status::Proved,
                    by: "interval analysis (zoni-codegen)".into(),
                });
            }
        }
        let n_req = f.contract.requires.len();
        let n_ens = f.contract.ensures.len() - f.contract.implied.min(f.contract.ensures.len());
        if let Some(p) = proof.filter(|p| p.unsupported.is_none() && n_ens + n_req > 0) {
            let (status, value) = if p.vacuous {
                (Status::Violated, "requires are unsatisfiable (vacuous)".to_string())
            } else if p.contract_refuted > 0 {
                (Status::Violated, format!("{} of {} proof obligations refuted", p.contract_refuted, p.contract_total))
            } else if p.contract_proved == p.contract_total {
                (Status::Proved, format!("{n_req} requires, {n_ens} ensures"))
            } else {
                (Status::Unknown, format!("{} of {} proof obligations proved", p.contract_proved, p.contract_total))
            };
            claims.push(Claim { property: "contract".into(), value, status, by: "SMT proof (Z3), counterexamples replayed in the interpreter".into() });
        } else if n_req + n_ens > 0 {
            claims.push(Claim {
                property: "contract clauses".into(),
                value: format!("{n_req} requires, {n_ens} ensures"),
                status: Status::Checked,
                by: "run-time checks in the interpreter (static proof: see `zoni prove`)".into(),
            });
        }
        if f.origin == Origin::TypeScript {
            claims.push(Claim {
                property: "TypeScript → Core translation".into(),
                value: "same results as Node".into(),
                status: Status::Tested,
                by: "differential testing (`zoni diff`)".into(),
            });
            claims.push(Claim {
                property: "input buffer".into(),
                value: "attached and unchanged during the call".into(),
                status: Status::Assumed,
                by: "native boundary".into(),
            });
        }
        out.push(FunctionEvidence { name: f.name.clone(), claims });
    }
    out
}

pub fn render(ev: &[FunctionEvidence]) -> String {
    let mut s = String::new();
    for f in ev {
        s.push_str(&format!("{}\n", f.name));
        for c in &f.claims {
            s.push_str(&format!("  {:<32} {:<38} {:<20} {}\n", c.property, c.value, c.status.name(), c.by));
        }
        s.push('\n');
    }
    s
}

pub fn to_json(ev: &[FunctionEvidence]) -> String {
    let fns: Vec<String> = ev
        .iter()
        .map(|f| {
            let claims: Vec<String> = f
                .claims
                .iter()
                .map(|c| {
                    format!(
                        "{{\"property\":{},\"value\":{},\"status\":{},\"by\":{}}}",
                        json_str(&c.property),
                        json_str(&c.value),
                        json_str(c.status.name()),
                        json_str(&c.by)
                    )
                })
                .collect();
            format!("{{\"function\":{},\"claims\":[{}]}}", json_str(&f.name), claims.join(","))
        })
        .collect();
    format!("[{}]", fns.join(","))
}
