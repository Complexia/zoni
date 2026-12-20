//! Fingerprints that tie evidence to the exact code it is about.
//!
//! A function's *own* fingerprint hashes its Core text (signature, contract
//! and body, but not source positions, so reformatting does not invalidate
//! evidence) together with the definitions of the structs it uses. Its
//! *deep* fingerprint also covers every function it calls, transitively. A
//! saved claim is current only while the deep fingerprint is unchanged.

use std::collections::{BTreeSet, HashMap};

use zoni_core::ir::*;
use zoni_core::print;
use zoni_core::Ty;

#[derive(Clone, Debug)]
pub struct Fingerprint {
    pub name: String,
    pub own: String,
    pub deep: String,
    /// Transitive callees, sorted.
    pub deps: Vec<String>,
}

fn fnv(data: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn hex(h: u64) -> String {
    format!("{h:016x}")
}

fn structs_in(t: &Ty, m: &Module, out: &mut BTreeSet<u32>) {
    match t {
        Ty::Struct(id) => {
            if out.insert(*id) {
                for (_, ft) in &m.structs[*id as usize].fields {
                    structs_in(ft, m, out);
                }
            }
        }
        Ty::Slice(e) | Ty::Option(e) | Ty::Vec(e) => structs_in(e, m, out),
        _ => {}
    }
}

fn callees(f: &Function) -> BTreeSet<FnId> {
    let mut out = BTreeSet::new();
    let mut add = |e: &Expr| {
        if let ExprKind::Call(g, _) = e.kind {
            out.insert(g);
        }
    };
    walk_block_exprs(&f.body, &mut add);
    for c in f.contract.requires.iter().chain(&f.contract.ensures) {
        walk_expr(c, &mut add);
    }
    out
}

pub fn fingerprints(m: &Module) -> Vec<Fingerprint> {
    let own: Vec<u64> = m
        .functions
        .iter()
        .map(|f| {
            let mut text = print::function_to_string(m, f);
            let mut used = BTreeSet::new();
            for l in &f.locals {
                structs_in(&l.ty, m, &mut used);
            }
            structs_in(&f.ret, m, &mut used);
            for id in used {
                let s = &m.structs[id as usize];
                text.push_str(&format!("\nstruct {} {:?}", s.name, s.fields));
            }
            fnv(&text)
        })
        .collect();
    let direct: Vec<BTreeSet<FnId>> = m.functions.iter().map(callees).collect();
    let mut out = vec![];
    for (i, f) in m.functions.iter().enumerate() {
        // Transitive closure.
        let mut seen = BTreeSet::new();
        let mut stack: Vec<FnId> = direct[i].iter().copied().collect();
        while let Some(g) = stack.pop() {
            if seen.insert(g) {
                stack.extend(direct[g as usize].iter().copied());
            }
        }
        let mut deep = format!("{}", own[i]);
        let mut deps = vec![];
        for g in &seen {
            if *g as usize == i {
                continue;
            }
            deep.push_str(&format!(" {}={}", m.functions[*g as usize].name, own[*g as usize]));
            deps.push(m.functions[*g as usize].name.clone());
        }
        deps.sort();
        out.push(Fingerprint { name: f.name.clone(), own: hex(own[i]), deep: hex(fnv(&deep)), deps });
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Freshness {
    Current,
    /// The function itself changed.
    Changed,
    /// A callee changed (named).
    CalleeChanged(Vec<String>),
    /// The function no longer exists.
    Removed,
}

/// Compare saved fingerprints `(name, own, deep)` with the current module.
pub fn freshness(saved: &[(String, String, String)], m: &Module) -> Vec<(String, Freshness)> {
    let now = fingerprints(m);
    let by: HashMap<&str, &Fingerprint> = now.iter().map(|f| (f.name.as_str(), f)).collect();
    let saved_own: HashMap<&str, &str> = saved.iter().map(|(n, o, _)| (n.as_str(), o.as_str())).collect();
    saved
        .iter()
        .map(|(name, own, deep)| {
            let st = match by.get(name.as_str()) {
                None => Freshness::Removed,
                Some(f) if &f.own != own => Freshness::Changed,
                Some(f) if &f.deep != deep => {
                    let changed: Vec<String> = f
                        .deps
                        .iter()
                        .filter(|d| match (saved_own.get(d.as_str()), by.get(d.as_str())) {
                            (Some(o), Some(n)) => *o != n.own,
                            _ => true,
                        })
                        .cloned()
                        .collect();
                    Freshness::CalleeChanged(changed)
                }
                Some(_) => Freshness::Current,
            };
            (name.clone(), st)
        })
        .collect()
}
