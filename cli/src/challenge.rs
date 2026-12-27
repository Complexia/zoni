//! `zoni challenge`: how much of a function's behavior does its
//! specification pin down?
//!
//! For each function with a contract (or an effect, allocation or panic
//! declaration), plant deliberate mistakes in its Core body (`mutate.rs`)
//! and ask whether the *original* specification still accepts the wrong
//! code. A mutant is
//!
//! - **killed** when `zoni prove` no longer proves every obligation for it
//!   (or `zoni verify` finds a broken budget);
//! - **survived** (a specification gap) when every obligation is still
//!   proved and the reference interpreter finds an input on which it
//!   behaves differently from the original;
//! - **possibly equivalent** when every obligation is still proved and no
//!   generated input tells it apart from the original.
//!
//! The challenge measures a specification; it does not prove it complete.
//! A survivor is a concrete wrong implementation that the contract accepts.
//! No survivors means only that none of these mistakes got through.

use std::collections::HashSet;
use std::rc::Rc;

use zoni_core::diag::json_str;
use zoni_core::{Function, Module, ParamMode, SourceFile, Span, Ty};
use zoni_interp::{Interpreter, Trap, TrapKind, Value};

use crate::diff::{self, Rng};
use crate::mutate::{self, Family, Mutant};

pub struct Options {
    pub z3: String,
    pub timeout_ms: u32,
    pub max_mutants: usize,
    pub cases: usize,
    pub seed: u64,
    pub function: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Verdict {
    /// `kind` is `refuted`, `unproved`, `unknown`, `unsupported`, `vacuous`
    /// or `budget`.
    Killed { kind: &'static str, detail: String },
    /// `diverges`: on that input the mutant does not finish (the step or
    /// depth limit), so only a termination proof could reject it: `zoni
    /// prove` checks partial correctness.
    Survived { input: String, original: String, mutant: String, diverges: bool },
    /// No case was available to compare; the mutant passes every proof.
    SurvivedUntested,
    PossiblyEquivalent,
}

pub struct MutantReport {
    pub family: Family,
    pub description: String,
    pub at: String,
    pub verdict: Verdict,
}

pub struct FnReport {
    pub name: String,
    pub at: String,
    pub skipped: Option<String>,
    /// The original's obligations, and how many of them are proved. A
    /// mutant must prove the same ones.
    pub obligations: usize,
    pub proved: usize,
    pub candidates: usize,
    pub duplicates: usize,
    pub ill_typed: usize,
    pub cases: usize,
    pub mutants: Vec<MutantReport>,
}

impl FnReport {
    pub fn count(&self, pred: impl Fn(&Verdict) -> bool) -> usize {
        self.mutants.iter().filter(|m| pred(&m.verdict)).count()
    }
    pub fn killed(&self) -> usize {
        self.count(|v| matches!(v, Verdict::Killed { .. }))
    }
    pub fn survived(&self) -> usize {
        self.count(|v| matches!(v, Verdict::Survived { .. } | Verdict::SurvivedUntested))
    }
    pub fn diverging(&self) -> usize {
        self.count(|v| matches!(v, Verdict::Survived { diverges: true, .. }))
    }
    pub fn equivalent(&self) -> usize {
        self.count(|v| matches!(v, Verdict::PossiblyEquivalent))
    }
}

/// Whether `f` states anything the challenge can test.
pub fn has_spec(f: &Function) -> bool {
    let c = &f.contract;
    !c.requires.is_empty() || c.ensures.len() > c.implied || c.effects.is_some() || c.allocations.is_some() || c.panics_never
}

fn loc(src: &SourceFile, span: Span) -> String {
    let (l, c) = src.line_col(span.lo);
    format!("{}:{l}:{c}", src.name)
}

/// Declared budgets that `f` breaks (`zoni verify`'s ZV0101/ZV0102). Trap
/// claims (ZV0103, the `panic` effect) are left to the prover: a function
/// whose trap obligations are all proved cannot trap.
fn budget_violations(m: &Module, f: &Function, src: &SourceFile) -> Vec<String> {
    let fx = zoni_verify::effects::analyze(m);
    zoni_verify::effects::check(m, &fx, src)
        .into_iter()
        .filter(|d| d.message.split('`').nth(1) == Some(f.name.as_str()))
        .filter(|d| d.code == "ZV0102" || (d.code == "ZV0101" && d.message.contains("`alloc`")))
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect()
}

/// Why `zoni prove` does not accept `fid` in `m`, or `None` if it does.
fn proof_failure(m: &Module, fid: usize, src: &SourceFile, opts: &zoni_prove::Options, known: &[(zoni_prove::ObKind, Span, Option<String>)]) -> Option<(&'static str, String)> {
    let p = zoni_prove::prove_function(m, fid as u32, opts);
    if let Some(u) = &p.unsupported {
        return Some(("unsupported", u.clone()));
    }
    if p.vacuous {
        return Some(("vacuous", "the preconditions became unsatisfiable".into()));
    }
    for o in &p.obligations {
        if known.iter().any(|(k, s, v)| *k == o.kind && *s == o.span && *v == o.via) {
            continue;
        }
        let what = format!("{} ({})", o.kind.describe(), loc(src, o.span));
        match &o.status {
            zoni_prove::Status::Proved => {}
            zoni_prove::Status::Refuted { args, .. } => return Some(("refuted", format!("{what}; counterexample ({})", args.join(", ")))),
            zoni_prove::Status::Unproved { .. } => return Some(("unproved", what)),
            zoni_prove::Status::Unknown => return Some(("unknown", what)),
        }
    }
    None
}

// ---- cases -------------------------------------------------------------------

/// Integer literals anywhere in the module, and their neighbours: boundary
/// values the code and its contract talk about.
fn literal_pool(m: &Module) -> Vec<i128> {
    let mut out = std::collections::BTreeSet::new();
    let mut add = |e: &zoni_core::Expr| {
        zoni_core::ir::walk_expr(e, &mut |x| match x.kind {
            zoni_core::ExprKind::Lit(zoni_core::Lit::Int(v)) => {
                out.extend([v - 1, v, v + 1]);
            }
            zoni_core::ExprKind::Lit(zoni_core::Lit::F64(v)) if v.fract() == 0.0 && v.abs() < 1e16 => {
                out.extend([v as i128 - 1, v as i128, v as i128 + 1]);
            }
            _ => {}
        })
    };
    for f in &m.functions {
        zoni_core::ir::walk_block_exprs(&f.body, &mut |e| add(e));
        for c in f.contract.requires.iter().chain(&f.contract.ensures) {
            add(c);
        }
    }
    out.into_iter().collect()
}

struct Gen<'a> {
    m: &'a Module,
    numbers: Vec<String>,
    overridden: bool,
    lits: Vec<i128>,
    /// Byte values among the literals: what the code compares bytes with.
    lit_bytes: Vec<u8>,
    /// Byte strings from every `// @case` line in the file.
    samples: Vec<Vec<u8>>,
}

impl Gen<'_> {
    fn value(&self, t: &Ty, rng: &mut Rng) -> Option<Value> {
        let lit = |rng: &mut Rng, ok: &dyn Fn(i128) -> bool| -> Option<i128> {
            let c: Vec<i128> = self.lits.iter().copied().filter(|&v| ok(v)).collect();
            (!c.is_empty()).then(|| c[rng.below(c.len() as u64) as usize])
        };
        Some(match t {
            Ty::F64 if !self.lits.is_empty() && rng.below(5) == 0 => Value::F64(lit(rng, &|_| true)? as f64),
            Ty::Int(it) if !self.overridden && rng.below(4) == 0 => match lit(rng, &|v| it.contains(v)) {
                Some(v) => Value::Int(v),
                None => crate::parse_arg(t, &diff::pick_arg(t, &self.numbers, self.overridden, rng)).ok()?,
            },
            Ty::Slice(e) if **e == Ty::Int(zoni_core::IntTy::U8) && rng.below(4) != 0 => {
                let byte = |rng: &mut Rng| -> u8 {
                    match rng.below(4) {
                        0 | 1 if !self.lit_bytes.is_empty() => self.lit_bytes[rng.below(self.lit_bytes.len() as u64) as usize],
                        2 => 0x30 + rng.below(10) as u8,
                        _ => rng.below(256) as u8,
                    }
                };
                let b: Vec<u8> = match rng.below(3) {
                    // A sample from the file's explicit cases, or a prefix of one.
                    0 if !self.samples.is_empty() => {
                        let s = &self.samples[rng.below(self.samples.len() as u64) as usize];
                        let n = if rng.below(2) == 0 { s.len() } else { rng.below(s.len() as u64 + 1) as usize };
                        s[..n].to_vec()
                    }
                    // A length the code compares with.
                    1 => {
                        let n = lit(rng, &|v| (0..=2048).contains(&v)).unwrap_or(0) as usize;
                        (0..n).map(|_| byte(rng)).collect()
                    }
                    // Short, biased toward the bytes the code looks for.
                    _ => {
                        let n = rng.below(24) as usize;
                        (0..n).map(|_| byte(rng)).collect()
                    }
                };
                Value::bytes(&b)
            }
            Ty::F64 | Ty::Bool | Ty::Int(_) => crate::parse_arg(t, &diff::pick_arg(t, &self.numbers, self.overridden, rng)).ok()?,
            Ty::Slice(e) if **e == Ty::Int(zoni_core::IntTy::U8) => crate::parse_arg(t, &diff::pick_arg(t, &self.numbers, self.overridden, rng)).ok()?,
            Ty::Slice(e) | Ty::Vec(e) => {
                let n = rng.below(7) as usize;
                let v: Option<Vec<Value>> = (0..n).map(|_| self.value(e, rng)).collect();
                let v = v?;
                if matches!(t, Ty::Vec(_)) {
                    Value::Vec(zoni_interp::Buf::new(v))
                } else {
                    Value::Slice(zoni_interp::Buf::new(v), 0, n)
                }
            }
            Ty::Option(inner) => {
                if rng.below(3) == 0 {
                    Value::Opt(None)
                } else {
                    Value::Opt(Some(Box::new(self.value(inner, rng)?)))
                }
            }
            Ty::Struct(sid) => {
                let fs: Option<Vec<Value>> = self.m.structs[*sid as usize].fields.iter().map(|(_, ft)| self.value(ft, rng)).collect();
                Value::Struct(Rc::new(fs?))
            }
            Ty::Unit => Value::Unit,
        })
    }
}

impl Gen<'_> {
    /// Relate the arguments, the way real calls do: a numeric argument is an
    /// index into a byte slice argument, or one byte slice is a piece of
    /// another that starts after, and ends at, a byte the code looks for.
    fn shape(&self, tys: &[Ty], args: &mut [Value], rng: &mut Rng) {
        let u8s = Ty::slice(Ty::Int(zoni_core::IntTy::U8));
        let slices: Vec<usize> = (0..tys.len()).filter(|&i| tys[i] == u8s).collect();
        let nums: Vec<usize> = (0..tys.len()).filter(|&i| tys[i].is_numeric()).collect();
        let Some(&a) = slices.first() else { return };
        let buf: Vec<u8> = args[a].elements().iter().map(|v| v.as_int() as u8).collect();
        let mut start = None;
        if slices.len() >= 2 && rng.below(3) == 0 {
            let starts: Vec<usize> = std::iter::once(0).chain((0..buf.len()).filter(|&i| self.lit_bytes.contains(&buf[i])).map(|i| i + 1)).collect();
            let p = starts[rng.below(starts.len() as u64) as usize].min(buf.len());
            let ends: Vec<usize> = (p..buf.len()).filter(|&j| self.lit_bytes.contains(&buf[j])).collect();
            let q = if !ends.is_empty() && rng.below(4) != 0 { ends[rng.below(ends.len().min(3) as u64) as usize] } else { p + rng.below((buf.len() - p) as u64 + 1) as usize };
            args[slices[1]] = Value::bytes(&buf[p..q]);
            start = Some(p);
        }
        for (k, &i) in nums.iter().enumerate() {
            let v = match (k, start) {
                (0, Some(p)) => p as i128,
                _ if rng.below(3) == 0 => rng.below(buf.len() as u64 + 2) as i128,
                _ => continue,
            };
            args[i] = match &tys[i] {
                Ty::F64 => Value::F64(v as f64),
                Ty::Int(it) if it.contains(v) => Value::Int(v),
                _ => continue,
            };
        }
    }
}

/// An argument as it can be typed back into `zoni run`.
fn show_arg(m: &Module, t: &Ty, v: &Value) -> String {
    match (t, v) {
        (Ty::Slice(e), Value::Slice(..)) if **e == Ty::Int(zoni_core::IntTy::U8) => {
            let b = v.elements();
            if b.len() > 64 {
                let head: String = b[..64].iter().map(|x| format!("{:02x}", x.as_int())).collect();
                format!("hex:{head}… ({} bytes)", b.len())
            } else {
                format!("hex:{}", b.iter().map(|x| format!("{:02x}", x.as_int())).collect::<String>())
            }
        }
        (Ty::F64, Value::F64(x)) if *x == 0.0 && x.is_sign_negative() => "-0".into(),
        (Ty::F64, Value::F64(x)) => zoni_interp::js::number_to_string(*x),
        _ => zoni_prove::show_typed(m, t, v),
    }
}

#[derive(Clone)]
enum Outcome {
    Returned { value: Value, inout: Vec<Value>, allocations: u64 },
    Trapped(TrapKind),
    /// The interpreter itself failed (a mutant it cannot run).
    Crashed,
}

fn run(m: &Module, fid: usize, args: Vec<Value>, contracts: bool) -> Result<(Value, Vec<Value>, u64), Trap> {
    let mut it = Interpreter::new(m);
    it.fuel = 2_000_000;
    it.max_depth = 2_000;
    it.check_contracts = contracts;
    // The run may write its byte arrays: work on copies, and return those
    // (not a parameter's final value, which may be another view) for them.
    let args = zoni_interp::fresh_copies(&args);
    let (v, mut finals) = it.call_full(fid as u32, args.clone(), Span::DUMMY)?;
    for (i, a) in args.into_iter().enumerate() {
        if matches!(a, Value::Slice(..)) {
            finals[i] = a;
        }
    }
    Ok((v, finals, it.stats.allocations))
}

fn outcome(m: &Module, fid: usize, args: &[Value], count_allocs: bool) -> Outcome {
    let f = &m.functions[fid];
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(m, fid, args.to_vec(), false)));
    match r {
        Ok(Ok((value, finals, a))) => Outcome::Returned {
            value,
            inout: finals.into_iter().enumerate().filter(|(i, v)| f.mode(*i) == ParamMode::InOut || matches!(v, Value::Slice(..))).map(|(_, v)| v).collect(),
            allocations: if count_allocs { a } else { 0 },
        },
        Ok(Err(t)) => Outcome::Trapped(t.kind),
        Err(_) => Outcome::Crashed,
    }
}

fn same(a: &Outcome, b: &Outcome) -> bool {
    match (a, b) {
        (Outcome::Returned { value: v, inout: i, allocations: n }, Outcome::Returned { value: w, inout: j, allocations: k }) => {
            v.same(w) && n == k && i.len() == j.len() && i.iter().zip(j).all(|(x, y)| x.same(y))
        }
        (Outcome::Trapped(x), Outcome::Trapped(y)) => x == y,
        _ => false,
    }
}

fn show_outcome(m: &Module, f: &Function, o: &Outcome) -> String {
    match o {
        Outcome::Returned { value, inout, allocations } => {
            let mut s = format!("returns {}", zoni_prove::show_result(m, f, value));
            // `inout` holds the in-out parameters and the slices; the slices
            // are worth showing only where the function writes some.
            let writes = m.functions.iter().position(|g| g.name == f.name).is_some_and(|i| zoni_core::ir::stores(m)[i]);
            let held = (0..f.params.len()).filter(|&i| f.mode(i) == ParamMode::InOut || matches!(f.local(f.params[i]).ty, Ty::Slice(_)));
            for (i, v) in held.zip(inout) {
                let l = f.local(f.params[i]);
                if f.mode(i) == ParamMode::InOut || writes {
                    s.push_str(&format!(", {} = {}", l.name, zoni_prove::show_typed(m, &l.ty, v)));
                }
            }
            if *allocations > 0 {
                s.push_str(&format!(", {allocations} allocation(s)"));
            }
            s
        }
        Outcome::Trapped(TrapKind::FuelExhausted) => "does not finish (step limit exceeded)".into(),
        Outcome::Trapped(k) => format!("traps: {}", k.describe()),
        Outcome::Crashed => "cannot be run".into(),
    }
}

/// Inputs for `f` that satisfy its `requires` and on which the original
/// finishes: explicit `// @case` lines, then generated ones.
fn cases(m: &Module, fid: usize, src: &SourceFile, opts: &Options) -> Vec<(Vec<Value>, Outcome)> {
    let f = &m.functions[fid];
    let tys = f.param_tys();
    let overrides = diff::number_overrides(src);
    let overridden = overrides.contains_key(&f.name);
    let numbers = overrides.get(&f.name).cloned().unwrap_or_else(|| diff::NUMBERS.iter().map(|s| s.to_string()).collect());
    let lits = literal_pool(m);
    let lit_bytes = lits.iter().filter(|v| (0..=255).contains(*v)).map(|&v| v as u8).collect();
    let samples = diff::explicit_cases(src)
        .iter()
        .flat_map(|c| c.args.iter().filter_map(|a| a.strip_prefix("hex:").and_then(crate::decode_hex)))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let g = Gen { m, numbers, overridden, lits, lit_bytes, samples };
    let mut raw: Vec<Vec<Value>> = vec![];
    for c in diff::explicit_cases(src).into_iter().filter(|c| c.function == f.name && c.args.len() == tys.len()) {
        if let Ok(v) = tys.iter().zip(&c.args).map(|(t, a)| crate::parse_arg(t, a)).collect::<Result<Vec<_>, _>>() {
            raw.push(v);
        }
    }
    let mut rng = Rng::new(opts.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (fid as u64 + 1));
    let mut tries = 0;
    while raw.len() < opts.cases + 64 && tries < opts.cases * 4 {
        tries += 1;
        if let Some(mut v) = tys.iter().map(|t| g.value(t, &mut rng)).collect::<Option<Vec<_>>>() {
            g.shape(&tys, &mut v, &mut rng);
            raw.push(v);
        }
    }
    let count_allocs = f.contract.allocations.is_some() || f.contract.effects.is_some();
    let mut seen = HashSet::new();
    let mut out = vec![];
    for args in raw {
        if out.len() >= opts.cases {
            break;
        }
        let key: Vec<String> = tys.iter().zip(&args).map(|(t, v)| format!("{v:?}{}", show_arg(m, t, v))).collect();
        if !seen.insert(key) {
            continue;
        }
        // Inputs outside the `requires` are not the contract's business.
        match run(m, fid, args.clone(), true) {
            Err(t) if t.kind == TrapKind::RequiresViolated && t.function == f.name => continue,
            Err(t) if matches!(t.kind, TrapKind::FuelExhausted | TrapKind::StackExhausted) => continue,
            _ => {}
        }
        let o = outcome(m, fid, &args, count_allocs);
        if matches!(o, Outcome::Crashed | Outcome::Trapped(TrapKind::FuelExhausted | TrapKind::StackExhausted)) {
            continue;
        }
        out.push((args, o));
    }
    out
}

// ---- driver ------------------------------------------------------------------

pub fn challenge(src: &SourceFile, m: &Module, opts: &Options) -> Vec<FnReport> {
    let popts = zoni_prove::Options { z3: opts.z3.clone(), timeout_ms: opts.timeout_ms, inline_depth: 4, dump: None, stop_at_failure: false, rlimit: 0, early_exit: None, retry_as_doubles: false };
    let mut reports = vec![];
    for (fid, f) in m.functions.iter().enumerate() {
        if opts.function.as_ref().is_some_and(|n| n != &f.name) || !has_spec(f) {
            continue;
        }
        let mut r = FnReport { name: f.name.clone(), at: loc(src, f.span), skipped: None, obligations: 0, proved: 0, candidates: 0, duplicates: 0, ill_typed: 0, cases: 0, mutants: vec![] };
        let p0 = zoni_prove::prove_function(m, fid as u32, &popts);
        r.obligations = p0.obligations.len();
        r.proved = p0.obligations.iter().filter(|o| o.status == zoni_prove::Status::Proved).count();
        let refuted = p0.obligations.iter().filter(|o| matches!(o.status, zoni_prove::Status::Refuted { .. })).count();
        let why = match (&p0.unsupported, p0.vacuous) {
            (Some(u), _) => Some(format!("the prover does not support it: {u}")),
            (_, true) => Some("its preconditions are unsatisfiable".into()),
            _ if refuted > 0 => Some(format!("the original is refuted ({refuted} of {} obligations): fix the code or the contract first", r.obligations)),
            _ => None,
        };
        if why.is_some() {
            r.skipped = why;
            reports.push(r);
            continue;
        }
        // What the original does not prove (a missing invariant, a timeout)
        // is not asked of the mutants either.
        let known: Vec<(zoni_prove::ObKind, Span, Option<String>)> =
            p0.obligations.iter().filter(|o| o.status != zoni_prove::Status::Proved).map(|o| (o.kind.clone(), o.span, o.via.clone())).collect();
        let mopts = zoni_prove::Options { early_exit: Some(known.clone()), ..zoni_prove::Options { z3: opts.z3.clone(), timeout_ms: opts.timeout_ms, inline_depth: 4, dump: None, stop_at_failure: false, rlimit: 0, early_exit: None, retry_as_doubles: false } };
        let b0 = budget_violations(m, f, src);
        if !b0.is_empty() {
            r.skipped = Some(format!("the original breaks its declared budget ({})", b0.join("; ")));
            reports.push(r);
            continue;
        }

        // Candidates: well-formed and distinct from the original and each other.
        let original_text = zoni_core::print::function_to_string(m, f);
        let mut seen = HashSet::from([original_text]);
        let mut valid: Vec<(Mutant, Module)> = vec![];
        let source = |sp: Span| -> Option<String> {
            if sp.hi <= sp.lo || sp.hi as usize > src.text.len() {
                return None;
            }
            let t = src.snippet(sp).split_whitespace().collect::<Vec<_>>().join(" ");
            (!t.is_empty()).then_some(t)
        };
        for c in mutate::candidates(m, f, &source) {
            r.candidates += 1;
            let g = c.apply(f);
            if !seen.insert(zoni_core::print::function_to_string(m, &g)) {
                r.duplicates += 1;
                continue;
            }
            let mut mm = m.clone();
            mm.functions[fid] = g;
            if zoni_core::check::check_module(&mm).iter().any(|d| d.is_error()) {
                r.ill_typed += 1;
                continue;
            }
            valid.push((c, mm));
        }
        let picked = mutate::select(&valid.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>(), opts.max_mutants);
        let picked: Vec<&(Mutant, Module)> = picked.iter().map(|&i| &valid[i]).collect();

        // Proofs, in parallel: each has its own solver.
        let verdicts: Vec<Option<(&'static str, String)>> = parallel(picked.len(), |i| {
            let (_, mm) = picked[i];
            let b = budget_violations(mm, &mm.functions[fid], src);
            if !b.is_empty() {
                return Some(("budget", b.join("; ")));
            }
            proof_failure(mm, fid, src, &mopts, &known)
        });

        // Survivors: does any input tell them apart from the original?
        let needs_cases = verdicts.iter().any(|v| v.is_none());
        let cs = if needs_cases { cases(m, fid, src, opts) } else { vec![] };
        r.cases = cs.len();
        let count_allocs = f.contract.allocations.is_some() || f.contract.effects.is_some();
        for ((c, mm), v) in picked.iter().map(|p| (&p.0, &p.1)).zip(verdicts) {
            let verdict = match v {
                Some((kind, detail)) => Verdict::Killed { kind, detail },
                None if cs.is_empty() => Verdict::SurvivedUntested,
                None => {
                    let diff = cs.iter().find_map(|(args, o)| {
                        let mo = outcome(mm, fid, args, count_allocs);
                        (!same(o, &mo)).then(|| (args, o.clone(), mo))
                    });
                    match diff {
                        Some((args, o, mo)) => {
                            let input = f.params.iter().zip(args).map(|(&p, v)| format!("{} = {}", f.local(p).name, show_arg(m, &f.local(p).ty, v))).collect::<Vec<_>>().join(", ");
                            let diverges = matches!(mo, Outcome::Trapped(TrapKind::FuelExhausted | TrapKind::StackExhausted));
                            Verdict::Survived { input, original: show_outcome(m, f, &o), mutant: show_outcome(mm, &mm.functions[fid], &mo), diverges }
                        }
                        None => Verdict::PossiblyEquivalent,
                    }
                }
            };
            r.mutants.push(MutantReport { family: c.family, description: c.description.clone(), at: loc(src, c.span), verdict });
        }
        reports.push(r);
    }
    reports
}

/// `work(i)` for `i in 0..n` on a few threads, results in order.
fn parallel<T: Send>(n: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(4, |p| p.get()).min(n.max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: std::sync::Mutex<Vec<Option<T>>> = std::sync::Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|sc| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn_scoped(sc, || loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if i >= n {
                        return;
                    }
                    let t = work(i);
                    done.lock().unwrap()[i] = Some(t);
                })
                .expect("spawn a prover thread");
        }
    });
    done.into_inner().unwrap().into_iter().map(|t| t.expect("every job ran")).collect()
}

// ---- output --------------------------------------------------------------------

pub fn render(reports: &[FnReport]) -> String {
    let mut s = String::new();
    for r in reports {
        s.push_str(&format!("{}  {}\n", r.name, r.at));
        if let Some(why) = &r.skipped {
            s.push_str(&format!("  skipped: {why}\n\n"));
            continue;
        }
        s.push_str(&format!("  original: {}/{} obligations proved{}\n", r.proved, r.obligations, if r.proved < r.obligations { "; mutants must prove the same ones" } else { "" }));
        s.push_str(&format!(
            "  {} mutants ({} candidates, {} duplicate, {} ill-typed): {} killed by proof, {} survived{}, {} possibly equivalent; {} cases\n",
            r.mutants.len(),
            r.candidates,
            r.duplicates,
            r.ill_typed,
            r.killed(),
            r.survived(),
            if r.diverging() > 0 { format!(" ({} only by not terminating, marked *)", r.diverging()) } else { String::new() },
            r.equivalent(),
            r.cases
        ));
        let mut kinds: Vec<(&str, usize)> = vec![];
        for m in &r.mutants {
            if let Verdict::Killed { kind, .. } = &m.verdict {
                match kinds.iter_mut().find(|(k, _)| k == kind) {
                    Some((_, n)) => *n += 1,
                    None => kinds.push((kind, 1)),
                }
            }
        }
        if !kinds.is_empty() {
            s.push_str(&format!("  killed: {}\n", kinds.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")));
        }
        for m in &r.mutants {
            match &m.verdict {
                Verdict::Survived { input, original, mutant, diverges } => {
                    let tag = if *diverges { "SURVIVED*  " } else { "SURVIVED   " };
                    s.push_str(&format!("  {tag} [{}] {}  {}\n", m.family.name(), m.description, m.at));
                    s.push_str(&format!("              differs on ({input}): original {original}, mutant {mutant}\n"));
                }
                Verdict::SurvivedUntested => {
                    s.push_str(&format!("  SURVIVED    [{}] {}  {}\n              (no input could be generated to compare it)\n", m.family.name(), m.description, m.at));
                }
                _ => {}
            }
        }
        for m in &r.mutants {
            if let Verdict::PossiblyEquivalent = m.verdict {
                s.push_str(&format!("  equivalent? [{}] {}  {}\n", m.family.name(), m.description, m.at));
            }
        }
        s.push('\n');
    }
    let done: Vec<&FnReport> = reports.iter().filter(|r| r.skipped.is_none()).collect();
    let total = |g: fn(&FnReport) -> usize| done.iter().map(|r| g(r)).sum::<usize>();
    s.push_str(&format!(
        "{} function(s) challenged, {} skipped: {} mutants, {} killed by proof, {} survived ({} by not terminating), {} possibly equivalent\n",
        done.len(),
        reports.len() - done.len(),
        total(|r| r.mutants.len()),
        total(|r| r.killed()),
        total(|r| r.survived()),
        total(|r| r.diverging()),
        total(|r| r.equivalent())
    ));
    s
}

pub fn to_json(file: &str, reports: &[FnReport]) -> String {
    let fns: Vec<String> = reports
        .iter()
        .map(|r| {
            let ms: Vec<String> = r
                .mutants
                .iter()
                .map(|m| {
                    let (outcome, extra) = match &m.verdict {
                        Verdict::Killed { kind, detail } => ("killed", format!(",\"killed_by\":{},\"detail\":{}", json_str(kind), json_str(detail))),
                        Verdict::Survived { input, original, mutant, diverges } => (
                            "survived",
                            format!(",\"input\":{},\"original\":{},\"mutant\":{},\"diverges\":{diverges}", json_str(input), json_str(original), json_str(mutant)),
                        ),
                        Verdict::SurvivedUntested => ("survived", ",\"input\":null".to_string()),
                        Verdict::PossiblyEquivalent => ("possibly-equivalent", String::new()),
                    };
                    format!(
                        "{{\"family\":{},\"description\":{},\"at\":{},\"outcome\":\"{outcome}\"{extra}}}",
                        json_str(m.family.name()),
                        json_str(&m.description),
                        json_str(&m.at)
                    )
                })
                .collect();
            format!(
                "{{\"function\":{},\"at\":{},\"skipped\":{},\"obligations\":{},\"proved\":{},\"candidates\":{},\"duplicates\":{},\"ill_typed\":{},\"cases\":{},\"generated\":{},\"killed\":{},\"survived\":{},\"diverging\":{},\"possibly_equivalent\":{},\"mutants\":[{}]}}",
                json_str(&r.name),
                json_str(&r.at),
                r.skipped.as_ref().map(|s| json_str(s)).unwrap_or("null".into()),
                r.obligations,
                r.proved,
                r.candidates,
                r.duplicates,
                r.ill_typed,
                r.cases,
                r.mutants.len(),
                r.killed(),
                r.survived(),
                r.diverging(),
                r.equivalent(),
                ms.join(",")
            )
        })
        .collect();
    format!("{{\"zoni_challenge\":1,\"file\":{},\"functions\":[{}]}}", json_str(file), fns.join(","))
}
