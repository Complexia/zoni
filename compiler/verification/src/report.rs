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

pub fn build(m: &Module, fx: &[FnEffects], lowering: &numbers::Report, violations: &[String]) -> Vec<FunctionEvidence> {
    let mut out = vec![];
    for (f, e) in m.functions.iter().zip(fx) {
        let mut claims = vec![];
        let violated = |what: &str| violations.iter().any(|v| v == &format!("{}:{what}", f.name));
        let effs: Vec<&str> = e
            .effects()
            .iter()
            .map(|x| match x {
                Effect::Alloc => "alloc",
                Effect::Panic => "panic",
            })
            .collect();
        claims.push(Claim {
            property: "effects".into(),
            value: if effs.is_empty() { "none".into() } else { effs.join(", ") },
            status: if violated("effects") { Status::Violated } else { Status::Proved },
            by: "call-graph effect inference".into(),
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
        let n_ens = f.contract.ensures.len();
        if n_req + n_ens > 0 {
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
