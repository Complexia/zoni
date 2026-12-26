//! Build evidence and strict builds.
//!
//! `zoni build --evidence FILE` records, per function, what the build
//! established and by what, with separate entries for:
//! - partial correctness (the contract holds for every call that returns),
//! - termination,
//! - trap freedom,
//! - memory safety of the executable,
//! - the contract about the compiled code.
//!
//! `--strict` fails the build when any guarantee the source requests is not
//! established. A guarantee counts as requested when the source states it:
//! `requires`/`ensures` clauses, `panics never`, declared effects or an
//! allocation budget. A guarantee fails when it is unproved, refuted,
//! unsupported by the prover, vacuous (unsatisfiable `requires`), assumed
//! from a callee whose own contract is not established, or (on the proved
//! Rattle path) left out or weakened in the compiled code.
//!
//! A strict build never retries a requested guarantee away. If the proved
//! Rattle build has to drop a contract to succeed, the strict build fails
//! and says which one.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use zoni_core::ir::*;
use zoni_core::SourceFile;
use zoni_prove::Status as Ob;
use zoni_verify::report::Status;

use crate::{RattleOutcome, VerifyOut};

/// What a termination proof claims: the same calls as partial correctness.
const TERMINATION_MEANS: &str = "every call that meets the function's `requires` finishes (returns or traps) rather than running forever";

/// What the backend established, as returned by the build.
#[derive(Default)]
pub struct Built {
    /// C backend: lowered functions compiled without the checks their trap
    /// proof covers.
    pub trap_free: Option<Vec<String>>,
    /// Proved Rattle build: the contract outcomes.
    pub rattle: Option<Vec<RattleOutcome>>,
    /// Proved Rattle build: for each function whose Rattle clauses assume
    /// parameter ranges number lowering stated, whether Z3 proved that every
    /// call in the lowered module meets them (`ranges_established`).
    pub ranges: Option<BTreeMap<String, Result<(), String>>>,
}

pub struct Settings<'a> {
    pub backend: &'a str,
    pub proved: bool,
    pub lowered: bool,
    pub trap_proofs: bool,
    pub output: &'a std::path::Path,
    pub strict: bool,
    /// `exe` or `node` (a Node-API addon).
    pub target: &'a str,
    /// The C compiler, for the trusted base.
    pub cc: &'a str,
    /// The optimization flag given to it.
    pub opt: &'a str,
}

fn sha256_file(p: &std::path::Path) -> Option<String> {
    Some(sha256_bytes(&std::fs::read(p).ok()?))
}

/// The source's hash is of the text that was compiled, not of the file
/// afterwards (it may have changed during the build).
fn sha256_bytes(b: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(b))
}

fn z3_version() -> Option<String> {
    let z3 = zoni_prove::z3::find()?;
    let out = std::process::Command::new(z3).arg("--version").output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Termination per function: `Ok(how)` when every execution of a call
/// that meets the `requires` ends (returns or traps, without relying on the
/// call-depth limit), or `Err(why not)`. A function terminates when it and
/// everything it can call are each fine on their own: every loop has a
/// `decreases` measure, a function in a recursive cycle has one too, and Z3
/// proved every measure (journal E29). Loop-free, non-recursive code needs
/// no measure.
///
/// A measure proof may rely on loop invariants, callee preconditions and
/// assumed callee contracts, so those must be established too in every
/// function from which a measured function can be reached (a measure's
/// proof assumed its function's `requires`, which each caller on the way
/// must meet).
fn terminates(m: &Module, proofs: &[zoni_prove::FnProof], established: &BTreeMap<String, bool>) -> Vec<Result<&'static str, String>> {
    fn loops(b: &Block, all: &mut usize, measured: &mut usize) {
        for s in b {
            match &s.kind {
                StmtKind::While { body, step, dec, .. } => {
                    *all += 1;
                    *measured += !dec.is_empty() as usize;
                    loops(body, all, measured);
                    loops(step, all, measured);
                }
                StmtKind::If { then_, else_, .. } => {
                    loops(then_, all, measured);
                    loops(else_, all, measured);
                }
                _ => {}
            }
        }
    }
    let n = m.functions.len();
    let (_, cyclic) = zoni_core::ir::call_sccs(m);
    let callees: Vec<BTreeSet<usize>> = m
        .functions
        .iter()
        .map(|f| {
            let mut out = BTreeSet::new();
            walk_block_exprs(&f.body, &mut |e| {
                if let ExprKind::Call(g, _) = e.kind {
                    out.insert(g as usize);
                }
            });
            out
        })
        .collect();
    let measured_any: Vec<bool> = m
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let (mut all, mut measured) = (0, 0);
            loops(&f.body, &mut all, &mut measured);
            measured > 0 || cyclic[i]
        })
        .collect();
    // Functions from which a measured function is reachable (themselves
    // included): their callee preconditions, invariants and assumed
    // contracts can decide whether a measure's proof applies.
    let reaches_measured: Vec<bool> = (0..n)
        .map(|i| {
            let mut seen = BTreeSet::from([i]);
            let mut work = vec![i];
            while let Some(g) = work.pop() {
                if measured_any[g] {
                    return true;
                }
                for &h in &callees[g] {
                    if seen.insert(h) {
                        work.push(h);
                    }
                }
            }
            false
        })
        .collect();
    let local: Vec<Result<(), String>> = m
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let (mut all, mut measured) = (0, 0);
            loops(&f.body, &mut all, &mut measured);
            if measured < all {
                return Err(format!("{} of its {all} loop(s) have no `decreases` measure", all - measured));
            }
            if cyclic[i] && f.contract.decreases.is_empty() {
                return Err("it is recursive and has no `decreases` measure".into());
            }
            if reaches_measured[i] {
                let Some(p) = proofs.iter().find(|p| p.name == f.name) else { return Err("Z3 is not available".into()) };
                if p.unsupported.is_some() || p.vacuous {
                    return Err("its proof is unsupported or vacuous".into());
                }
                // A refuted one first: it names the reason, with a replayed input.
                let open = |o: &&zoni_prove::Obligation| o.kind.is_termination() && o.status != Ob::Proved;
                if let Some(o) = p.obligations.iter().filter(open).find(|o| matches!(o.status, Ob::Refuted { .. })).or_else(|| p.obligations.iter().find(open)) {
                    return Err(format!("{}: {}", ob_status(&o.status), o.kind.describe()));
                }
                let relied = |k: &zoni_prove::ObKind| k.is_contract() && !matches!(k, zoni_prove::ObKind::Ensures(_) | zoni_prove::ObKind::Implied(_));
                if let Some(o) = p.obligations.iter().find(|o| relied(&o.kind) && o.status != Ob::Proved) {
                    return Err(format!("it relies on what is not established ({}: {})", ob_status(&o.status), o.kind.describe()));
                }
                if let Some(g) = p.assumed.iter().find(|g| !established.get(g.as_str()).copied().unwrap_or(false)) {
                    return Err(format!("it relies on the contract of `{g}`, which is not established"));
                }
            }
            Ok(())
        })
        .collect();
    (0..n)
        .map(|i| {
            if let Err(e) = &local[i] {
                return Err(e.clone());
            }
            // Everything reachable must be fine on its own.
            let mut seen = BTreeSet::from([i]);
            let mut work = vec![i];
            let mut measures = measured_any[i];
            while let Some(g) = work.pop() {
                for &h in &callees[g] {
                    if seen.insert(h) {
                        if local[h].is_err() {
                            return Err(format!("it can call `{}`, which is not shown to terminate", m.functions[h].name));
                        }
                        measures |= measured_any[h];
                        work.push(h);
                    }
                }
            }
            Ok(if measures { "Z3 proved every `decreases` measure it relies on, and every callee terminates" } else { "structural: no loops or recursion, and every callee terminates" })
        })
        .collect()
}

/// Which functions' contracts are established: the function's own proof
/// is complete (every non-trap obligation proved, supported, not vacuous)
/// and every callee contract it assumed is established too (greatest
/// fixpoint, so recursion through assumed contracts is partial correctness).
pub fn contracts_established(m: &Module, proofs: &[zoni_prove::FnProof]) -> BTreeMap<String, bool> {
    let proof_of = |name: &str| proofs.iter().find(|p| p.name == name);
    let mut ok: BTreeMap<String, bool> = m
        .functions
        .iter()
        .map(|f| {
            let own = proof_of(&f.name).is_some_and(|p| p.unsupported.is_none() && !p.vacuous && p.obligations.iter().filter(|o| o.kind.is_contract()).all(|o| o.status == Ob::Proved));
            (f.name.clone(), own)
        })
        .collect();
    loop {
        let mut changed = false;
        for f in &m.functions {
            if ok[&f.name] {
                if let Some(p) = proof_of(&f.name) {
                    if p.assumed.iter().any(|g| !ok.get(g).copied().unwrap_or(false)) {
                        ok.insert(f.name.clone(), false);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return ok;
        }
    }
}

/// Loop invariants a function states (each is an obligation to prove).
fn count_invariants(b: &Block) -> usize {
    b.iter()
        .map(|s| match &s.kind {
            StmtKind::While { body, step, inv, .. } => inv.len() + count_invariants(body) + count_invariants(step),
            StmtKind::If { then_, else_, .. } => count_invariants(then_) + count_invariants(else_),
            _ => 0,
        })
        .sum()
}

fn ob_status(s: &Ob) -> &'static str {
    match s {
        Ob::Proved => "proved",
        Ob::Refuted { .. } => "refuted",
        Ob::Unproved { .. } => "unproved",
        Ob::Unknown => "unknown",
    }
}

/// The evidence document and the requested guarantees that were not
/// established (each a sentence naming the function).
pub fn assemble(src: &SourceFile, path: &std::path::Path, m: &Module, v: &VerifyOut, built: &Built, s: &Settings) -> (Value, Vec<String>) {
    let mut failures: Vec<String> = vec![];
    let have_z3 = !v.proofs.is_empty() || m.functions.is_empty();
    if s.strict && !have_z3 {
        failures.push("Z3 is not available (set ZONI_Z3), so no contract or trap proof can be established".into());
    }
    let fps: BTreeMap<String, zoni_verify::evidence::Fingerprint> = zoni_verify::evidence::fingerprints(m).into_iter().map(|f| (f.name.clone(), f)).collect();
    let proof_of = |name: &str| v.proofs.iter().find(|p| p.name == name);

    let contract_ok = contracts_established(m, &v.proofs);
    let term = terminates(m, &v.proofs, &contract_ok);

    let mut fns = vec![];
    for (i, f) in m.functions.iter().enumerate() {
        let claims = v.ev.iter().find(|e| e.name == f.name).map(|e| e.claims.clone()).unwrap_or_default();
        let claim = |prop: &str| claims.iter().find(|c| c.property == prop || c.property.starts_with(prop));
        let n_req = f.contract.requires.len();
        let n_ens = f.contract.ensures.len();
        let n_inv = count_invariants(&f.body);
        let requested = n_req + n_ens + n_inv > 0;
        let proof = proof_of(&f.name);

        // Partial correctness.
        let (pc_status, pc_detail) = match proof {
            _ if !requested => ("none requested", String::new()),
            None => ("unproved", "Z3 is not available".to_string()),
            Some(p) if p.unsupported.is_some() => ("unsupported", p.unsupported.clone().unwrap_or_default()),
            Some(p) if p.vacuous => ("vacuous", "the `requires` clauses can never hold together".to_string()),
            Some(p) => {
                let bad: Vec<&zoni_prove::Obligation> = p.obligations.iter().filter(|o| o.kind.is_contract() && o.status != Ob::Proved).collect();
                if let Some(o) = bad.iter().find(|o| matches!(o.status, Ob::Refuted { .. })) {
                    ("refuted", format!("{} (line {})", o.kind.describe(), src.line_col(o.span.lo).0))
                } else if let Some(o) = bad.first() {
                    (ob_status(&o.status), format!("{} (line {})", o.kind.describe(), src.line_col(o.span.lo).0))
                } else if !contract_ok[&f.name] {
                    let weak: Vec<&String> = p.assumed.iter().filter(|g| !contract_ok.get(g.as_str()).copied().unwrap_or(false)).collect();
                    ("unproved", format!("assumes the contract of `{}`, which is not established", weak.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("`, `")))
                } else {
                    ("proved", String::new())
                }
            }
        };
        if requested && pc_status != "proved" {
            failures.push(format!("`{}`: contract {pc_status}{}", f.name, if pc_detail.is_empty() { String::new() } else { format!(": {pc_detail}") }));
        }
        // A callee's `requires` is a stated guarantee too: every call must
        // meet it, whether or not the caller states a contract of its own.
        if !requested {
            if let Some(p) = proof {
                if let Some(o) = p.obligations.iter().find(|o| matches!(o.kind, zoni_prove::ObKind::CalleeRequires(..)) && o.status != Ob::Proved) {
                    failures.push(format!("`{}`: {} is {} (line {})", f.name, o.kind.describe().trim_end_matches(" holds"), ob_status(&o.status), src.line_col(o.span.lo).0));
                }
            }
        }
        let obligations: Vec<Value> = proof
            .map(|p| {
                p.obligations
                    .iter()
                    .filter(|o| !o.kind.is_trap() || o.status != Ob::Proved)
                    .map(|o| json!({"what": o.kind.describe(), "line": src.line_col(o.span.lo).0, "status": ob_status(&o.status), "via": o.via}))
                    .collect()
            })
            .unwrap_or_default();

        // Termination, when the source states a measure.
        if let (true, Err(why)) = (f.contract.decreases_stated, &term[i]) {
            failures.push(format!("`{}`: termination not established: {why}", f.name));
        }

        // Trap freedom (on Core).
        let traps = claim("reachable traps");
        let traps_none = traps.is_some_and(|c| c.value == "none" && c.status == Status::Proved);
        if f.contract.panics_never && !traps_none {
            failures.push(format!("`{}`: `panics never` is not established ({})", f.name, traps.map(|c| format!("{}: {}", c.status.name(), c.value)).unwrap_or_else(|| "no analysis".into())));
        }
        // Effects and allocations.
        if f.contract.effects.is_some() {
            match claim("effects") {
                Some(c) if c.status == Status::Proved => {}
                c => failures.push(format!("`{}`: declared effects not established ({})", f.name, c.map(|c| format!("{}: {}", c.status.name(), c.by)).unwrap_or_default())),
            }
        }
        if let Some(n) = f.contract.allocations {
            match claim("heap allocations per call") {
                Some(c) if c.status == Status::Proved => {}
                c => failures.push(format!("`{}`: allocation budget {n} not established ({})", f.name, c.map(|c| format!("{}: {}", c.status.name(), c.value)).unwrap_or_default())),
            }
        }

        // The executable.
        let (mem, mem_by, omitted): (&str, String, Vec<String>) = match (s.backend, s.proved) {
            ("rattle", true) => ("proved", "Rattle proves the executable free of undefined behavior".into(), vec![]),
            ("c", _) => {
                let omitted: Vec<String> = built
                    .trap_free
                    .iter()
                    .flatten()
                    .filter(|n| *n == &f.name || n.starts_with(&format!("{}.", f.name)))
                    .cloned()
                    .collect();
                if omitted.is_empty() {
                    ("checked at run time", "every bounds, overflow, division, shift, conversion and unwrap check is kept".into(), omitted)
                } else {
                    ("checked at run time, except where proved", "checks a Z3 trap proof of the lowered code covers are omitted (TRUST.md: Z3, the encoding and the C backend are trusted)".into(), omitted)
                }
            }
            _ => ("checked at run time", "the generated code keeps every check".into(), vec![]),
        };
        let compiled = if s.backend == "rattle" && s.proved {
            match built.rattle.as_ref().and_then(|o| o.iter().find(|o| o.name == f.name)) {
                _ if !requested => json!({"status": "none requested"}),
                None if n_ens == 0 => json!({"status": "nothing to prove", "by": "no `ensures`: the `requires` and invariants are proved on Core, and Rattle proves the compiled code never panics"}),
                None => {
                    failures.push(format!("`{}`: its contract was not stated to Rattle", f.name));
                    json!({"status": "not proved", "by": "not stated to Rattle"})
                }
                Some(o) => {
                    // Rattle proved `ranges → clause`. The clause holds for the
                    // module's calls only where Z3 proved they meet the ranges.
                    let ranges = if o.specialized > 0 && o.stated > 0 {
                        Some(built.ranges.as_ref().and_then(|r| r.get(&f.name).cloned()).unwrap_or_else(|| Err("not checked".into())))
                    } else {
                        None
                    };
                    let ranges_ok = ranges.as_ref().is_none_or(|r| r.is_ok());
                    let complete = o.proved && o.untranslated == 0 && o.unrestated == 0 && o.from_core == n_ens && o.why_none.is_none() && ranges_ok;
                    let detail = if o.stated == 0 {
                        format!("not stated to Rattle: {}", o.why_none.clone().unwrap_or_default())
                    } else if !o.proved {
                        format!("{} clause(s) left out: Rattle {}", o.stated, if o.unexplained { "failed with an error that names no function" } else if o.rejected { "rejected what was stated" } else { "could not prove all of them" })
                    } else {
                        let own = match &ranges {
                            None => String::new(),
                            Some(Ok(())) => "; assuming the integer ranges number lowering specialized the parameters to, which Z3 proved every call in the module meets, while exported entries meet their own `requires`".into(),
                            Some(Err(why)) => format!("; assuming the integer ranges number lowering specialized the parameters to (the first {} `requires`), which are not established: {why}", o.specialized),
                        };
                        format!("Rattle proved {} clause(s); {} have no Rattle translation; {} have no exact restatement after number lowering{own}", o.from_core, o.untranslated, o.unrestated)
                    };
                    if !complete {
                        failures.push(format!("`{}`: contract weakened in the compiled code: {detail}", f.name));
                    }
                    json!({"status": if complete { "proved" } else { "partly proved" }, "by": "Rattle, about the compiled code, for every call that returns", "detail": detail})
                }
            }
        } else if requested {
            json!({"status": "not proved", "by": format!("the {} backend's translation is trusted; the contract is proved on Core", s.backend)})
        } else {
            json!({"status": "none requested"})
        };
        let fp = fps.get(&f.name);
        fns.push(json!({
            "name": f.name,
            "exported": f.exported,
            "fingerprint": fp.map(|p| json!({"own": p.own, "deep": p.deep})),
            "partial_correctness": {
                "status": pc_status,
                "detail": pc_detail,
                "requires": n_req,
                "ensures": n_ens,
                "means": "every call that meets the `requires` and returns satisfies the `ensures`",
                "by": "Z3 on Core; callee contracts assumed at calls and proved separately",
                "assumes": proof.map(|p| p.assumed.clone()).unwrap_or_default(),
                "obligations": obligations,
            },
            // Like partial correctness, termination is claimed only for calls
            // that meet the `requires`: outside it (an argument of `Infinity`,
            // say) the function may run forever, as it does in Node.
            "termination": match &term[i] {
                Ok(by) => json!({"status": "proved", "means": TERMINATION_MEANS, "by": by, "stated": f.contract.decreases_stated}),
                Err(why) => json!({"status": "not established", "means": TERMINATION_MEANS, "by": format!("{why}; only partial correctness is claimed"), "stated": f.contract.decreases_stated}),
            },
            "trap_freedom": traps.map(|c| json!({"status": if traps_none { "proved" } else { "not established" }, "reachable_traps": c.value, "analysis": c.status.name(), "by": c.by})),
            "memory_safety": {"status": mem, "by": mem_by, "checks_omitted_in": omitted},
            "compiled_code_contract": compiled,
            "claims": serde_json::from_str::<Value>(&zoni_verify::report::to_json(&[zoni_verify::report::FunctionEvidence { name: f.name.clone(), claims: claims.clone() }])).ok().and_then(|v| v[0].get("claims").cloned()),
        }));
    }
    let cc_trust = format!("the C backend's translation, and the C compiler (`{}`)", s.cc);
    let trusted: Vec<&str> = {
        let mut t = vec!["the TypeScript or .zn frontend's translation to Core (differentially tested against Node)", "Z3 and zoni's SMT encoding of Core (TRUST.md)"];
        match (s.backend, s.proved) {
            ("rattle", true) => t.push("Rattle's proof checker and code generator"),
            ("c", _) => t.push(cc_trust.as_str()),
            ("rust", _) => t.push("the Rattle backend's translation, and rustc"),
            _ => t.push("the Rattle backend's translation"),
        }
        if s.target == "node" {
            t.push("the Node-API glue (argument checks and result conversions) and the host's Node-API implementation (Node or Bun)");
        }
        if s.lowered {
            t.push("number lowering's specializations, checked by differential tests; on the Rattle path, Rattle re-proves the bounds they rely on");
        }
        t.push("the platform assumptions in TRUST.md");
        t
    };
    let doc = json!({
        "zoni_build_evidence": 1,
        "zoni_version": env!("CARGO_PKG_VERSION"),
        "source": {"path": path.display().to_string(), "sha256": sha256_bytes(src.text.as_bytes())},
        "output": {"path": s.output.display().to_string(), "sha256": sha256_file(s.output)},
        "backend": if s.backend == "rattle" && s.proved { "rattle-proved" } else { s.backend },
        "target": s.target,
        "number_lowering": s.lowered,
        "trap_proofs": s.trap_proofs,
        "cc": if s.backend == "c" { json!(s.cc) } else { json!(null) },
        "opt": if s.backend == "c" { json!(s.opt) } else { json!(null) },
        "z3": z3_version(),
        "strict": s.strict,
        "established": failures.is_empty(),
        "not_established": failures.clone(),
        "functions": fns,
        "trusted": trusted,
    });
    (doc, failures)
}
