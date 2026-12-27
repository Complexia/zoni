//! Static proof of Core contracts and trap freedom with an SMT solver.
//!
//! Each function is executed symbolically over mathematical integers.
//! Every operation that can trap produces an *obligation* (the operands are
//! in range, the index is in bounds, ...), as do callee preconditions, loop
//! invariants and the function's own `ensures` clauses. An obligation is
//! proved when `reach ∧ ¬condition` is unsatisfiable given the declared
//! `requires`. Otherwise the solver's model is turned into concrete
//! arguments and replayed in the reference interpreter: a counterexample
//! that reproduces is a confirmed bug; one that does not is reported as
//! unproved (typically a loop that needs an invariant).
//!
//! Integer values carry their type's range as a fact. Control flow merges
//! at joins (`ite`), so the formula grows linearly with the function.
//! Loops are cut with their invariants: variables the loop writes are
//! havocked, the invariant is assumed at the head and re-proved after the
//! step. Calls to functions with an `ensures` are modular (prove
//! `requires`, assume `ensures`); calls to other functions are inlined up
//! to a fixed depth, with their `requires` proved at the call. Code after an
//! inlined call is reached only if the callee returned, so it is checked
//! under the callee's return condition (`Cx::returned`). A modular callee's
//! `ensures` is assumed only under a fresh condition that the code after the
//! call, and nothing else, is conditioned on.
//!
//! The encoding is sound with respect to the reference interpreter for the
//! supported fragment (integers, bools, structs, options, byte slices).
//! In a function that can store into a byte array (`zoni_core::ir::stores`),
//! memory is one array of bytes indexed by address, held like a local
//! (`Cx::memory`), and a byte slice is an address and a length (`MEM`). A
//! parameter's address is an unconstrained integer, so two parameters may
//! overlap in any way, and a store through one slice is seen by every slice
//! that covers the element. Loops havoc memory if they can change it, and so
//! do modular calls. A copy (`slice()`) gets memory apart from the parameters
//! and earlier copies (`Cx::copy`). Every other function keeps one array per slice.
//! `f64` is encoded exactly in Z3's FloatingPoint theory (`fp.rs`), with
//! JavaScript's number conversions. Slices of non-integers are unsupported.

pub mod fp;
pub mod z3;

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

use zoni_core::ir::*;
use zoni_core::{IntTy, Span, Ty};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObKind {
    Overflow(&'static str),
    DivZero,
    Shift,
    Bounds,
    Unwrap,
    SubSlice,
    Cast,
    CalleeRequires(String, usize),
    InvariantEntry,
    InvariantPreserved,
    Ensures(usize),
    /// A clause the frontend added (see `Contract::implied`).
    Implied(String),
    /// Evaluating a contract clause cannot fail (the inner condition).
    WellDefined(Box<ObKind>),
    /// A `number` the proof tracks as an integer stays exact (|v| <= 2^53).
    /// Not a run-time failure: a precondition of the encoding.
    Exact,
    /// A loop's `decreases` measure is non-negative and gets smaller on
    /// every iteration (termination, not partial correctness).
    Decreases,
    /// A call within a recursive cycle makes the callee's `decreases`
    /// measure smaller than the caller's (termination).
    DecreasesCall(String),
    /// Where a `decreases` measure must decrease (a loop's back edge, a
    /// call within a recursive cycle), the measure before is an integer: a
    /// `number` clause is finite and integral, and the prover's reading of
    /// every clause, before and after, is its value (each exact-integer
    /// step in it stays within 2^53). Termination, like `Decreases`.
    MeasureInteger,
    /// A contract clause calls a function whose body has a loop or
    /// recursion (or lies past the inlining depth). The prover does not
    /// follow such a body in a clause, so it cannot show the call returns
    /// without trapping: never proved, never refuted.
    Opaque(String),
}

/// An element read, whose value the encoding assumes is in its type's range
/// wherever it is read.
fn elem_read(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Index(..) | ExprKind::Get(..) | ExprKind::Intrinsic(Intrinsic::JsIndex, _))
}

/// Whether the obligation is an `Opaque` call, possibly inside clauses.
pub fn opaque_kind(k: &ObKind) -> bool {
    match k {
        ObKind::Opaque(_) => true,
        ObKind::WellDefined(k) => opaque_kind(k),
        _ => false,
    }
}

impl ObKind {
    pub fn is_trap(&self) -> bool {
        !matches!(self, ObKind::CalleeRequires(..) | ObKind::Opaque(_) | ObKind::InvariantEntry | ObKind::InvariantPreserved | ObKind::Ensures(_) | ObKind::Implied(_) | ObKind::WellDefined(_) | ObKind::Exact) && !self.is_termination()
    }
    /// An obligation of a termination proof.
    pub fn is_termination(&self) -> bool {
        matches!(self, ObKind::Decreases | ObKind::DecreasesCall(_) | ObKind::MeasureInteger)
    }
    /// An obligation of partial correctness: neither a trap nor termination.
    pub fn is_contract(&self) -> bool {
        !self.is_trap() && !self.is_termination()
    }
    pub fn describe(&self) -> String {
        match self {
            ObKind::Overflow(op) => format!("`{op}` does not overflow"),
            ObKind::DivZero => "the divisor is not zero".into(),
            ObKind::Shift => "the shift amount is below the bit width".into(),
            ObKind::Bounds => "the index is in bounds".into(),
            ObKind::Unwrap => "the option is `Some`".into(),
            ObKind::SubSlice => "the sub-slice range is valid".into(),
            ObKind::Cast => "the conversion fits the target type".into(),
            ObKind::CalleeRequires(f, i) => format!("precondition {} of `{f}` holds", i + 1),
            ObKind::InvariantEntry => "the loop invariant holds on entry".into(),
            ObKind::InvariantPreserved => "the loop invariant is preserved".into(),
            ObKind::Ensures(i) => format!("ensures clause {} holds", i + 1),
            ObKind::Implied(what) => format!("{what} (implied)"),
            ObKind::WellDefined(k) => format!("the clause is well-defined: {}", k.describe()),
            ObKind::Exact => "the number stays an exact integer (|v| <= 2^53)".into(),
            ObKind::Decreases => "the loop's `decreases` measure is non-negative and decreases".into(),
            ObKind::DecreasesCall(g) => format!("the recursive call makes `{g}`'s `decreases` measure smaller"),
            ObKind::MeasureInteger => "the `decreases` measure is an integer where it must decrease (a `number` measure is finite and integral, and computed without rounding)".into(),
            ObKind::Opaque(g) => format!("the call to `{g}` returns without failing (not followed in a clause: `{g}` has a loop, recursion, or lies past the inlining depth)"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Proved,
    /// The solver found a counterexample and the interpreter reproduced the
    /// failure on it.
    Refuted { args: Vec<String>, replay: Replay },
    /// The solver found a model, but replaying it did not fail: the proof
    /// needs more information (usually a loop invariant).
    Unproved { args: Vec<String>, note: String },
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Obligation {
    pub kind: ObKind,
    pub span: Span,
    /// The callee this obligation was inlined from, if any.
    pub via: Option<String>,
    reach: String,
    cond: String,
    pub status: Status,
}

#[derive(Clone, Debug)]
pub struct FnProof {
    pub name: String,
    pub span: Span,
    /// Why the function could not be encoded.
    pub unsupported: Option<String>,
    /// `requires` is unsatisfiable: every other result is vacuous.
    pub vacuous: bool,
    pub obligations: Vec<Obligation>,
    /// Callee contracts assumed by modular reasoning.
    pub assumed: Vec<String>,
    /// The second reading (`Options::retry_as_doubles`): loop-carried
    /// `number`s are unknown doubles, not exact integers.
    pub doubles: bool,
}

impl FnProof {
    /// No trap is reachable. Trap proofs assume loop invariants and callee
    /// postconditions, so those (and callee preconditions) must hold too.
    pub fn traps_proved(&self) -> bool {
        self.unsupported.is_none() && self.obligations.iter().filter(|o| !matches!(o.kind, ObKind::Ensures(_) | ObKind::Implied(_)) && !o.kind.is_termination()).all(|o| o.status == Status::Proved)
    }
    pub fn ensures_proved(&self) -> bool {
        self.unsupported.is_none() && self.obligations.iter().filter(|o| o.kind.is_contract()).all(|o| o.status == Status::Proved)
    }
    pub fn all_proved(&self) -> bool {
        self.unsupported.is_none() && !self.vacuous && self.obligations.iter().all(|o| o.status == Status::Proved)
    }
    /// Every obligation except termination: what a trap proof that removes
    /// run-time checks relies on.
    pub fn proved_except_termination(&self) -> bool {
        self.unsupported.is_none() && !self.vacuous && self.obligations.iter().filter(|o| !o.kind.is_termination()).all(|o| o.status == Status::Proved)
    }
    /// Every termination obligation (loop and recursion measures).
    pub fn termination_proved(&self) -> bool {
        self.unsupported.is_none() && !self.vacuous && self.obligations.iter().filter(|o| o.kind.is_termination()).all(|o| o.status == Status::Proved)
    }
}

pub struct Options {
    pub z3: String,
    pub timeout_ms: u32,
    pub inline_depth: u32,
    /// Append the SMT transcript of each function.
    pub dump: Option<std::path::PathBuf>,
    /// Stop at the first obligation that is not proved, leaving it and the
    /// rest `Unknown` (no counterexample search). For callers that only ask
    /// whether everything is proved.
    pub stop_at_failure: bool,
    /// Z3's per-query resource limit (0: none). Builds use one, so what is
    /// proved, and so which checks are omitted, does not depend on load.
    pub rlimit: u64,
    /// With `Some(known)`: obligations listed in `known` (by kind, span and
    /// the callee they were inlined from) are not checked and stay
    /// `Unknown`; solving stops at the first other obligation that is not
    /// proved, and only the obligations up to it are returned. For callers
    /// that ask whether a variant proves everything an original proved
    /// (`zoni challenge`).
    pub early_exit: Option<Vec<(ObKind, Span, Option<String>)>>,
    /// When all that fails is that some `number` stays an exact integer, try
    /// again with loop-carried `number`s read as doubles, and every result
    /// of double arithmetic as unknown. A counter that no bound is known for
    /// (`values++`) then has nothing to prove, and costs nothing.
    /// For callers that ask about traps: exactness is no guarantee of the
    /// program, only what the integer reading relies on (journal E36).
    pub retry_as_doubles: bool,
}

/// Prove every function in `m`.
/// Prove every function. Each has its own solver process, so they run in
/// parallel (bounded by the machine's cores).
pub fn prove_module(m: &Module, opts: &Options) -> Vec<FnProof> {
    let n = m.functions.len();
    let workers = std::thread::available_parallelism().map_or(4, |p| p.get()).min(n.max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: std::sync::Mutex<Vec<Option<FnProof>>> = std::sync::Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|sc| {
        for _ in 0..workers {
            // Replaying a counterexample runs the interpreter, which can
            // recurse to the call-depth limit: give it the main thread's stack.
            std::thread::Builder::new().stack_size(1 << 30).spawn_scoped(sc, || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if i >= n {
                    return;
                }
                let p = prove_function(m, i as FnId, opts);
                done.lock().unwrap()[i] = Some(p);
            }).expect("start a prover thread");
        }
    });
    done.into_inner().unwrap().into_iter().map(|p| p.expect("every function proved")).collect()
}

pub fn prove_function(m: &Module, fid: FnId, opts: &Options) -> FnProof {
    let p = prove_reading(m, fid, opts, false);
    if !opts.retry_as_doubles || p.unsupported.is_some() {
        return p;
    }
    // Only the first failure counts, with or without `stop_at_failure`, so
    // that a build and `zoni prove --lowered` agree. Later ones may be about
    // integers past 2^53, which no double is.
    match p.obligations.iter().find(|o| o.status != Status::Proved) {
        Some(first) if first.kind == ObKind::Exact => {}
        _ => return p,
    }
    let q = prove_reading(m, fid, opts, true);
    // All or nothing: the two readings make different obligations.
    if q.unsupported.is_none() && q.obligations.iter().all(|o| o.status == Status::Proved) { q } else { p }
}

/// One attempt at `prove_function`. Loop-carried `number`s that enter their
/// loop as exact integers are read as integers, or, with `doubles`, as IEEE
/// doubles about which nothing is known; so is then what `+ - * / %` give on
/// doubles, and ToInt32 of one is any integer of its type. That only forgets
/// facts: the program's own values are among those considered, both where a
/// clause is assumed and where one is proved.
fn prove_reading(m: &Module, fid: FnId, opts: &Options, doubles: bool) -> FnProof {
    let f = &m.functions[fid as usize];
    SHAPE_ERROR.with(|s| s.set(false));
    let mut proof = FnProof { name: f.name.clone(), span: f.span, unsupported: None, vacuous: false, obligations: vec![], assumed: vec![], doubles };
    let sccs = zoni_core::ir::call_sccs(m).0;
    let loop_free = zoni_core::ir::loop_free(m);
    let mut cx = Cx { m, s: String::new(), n: 0, obs: vec![], unsupported: None, inline_depth: opts.inline_depth, assumed: BTreeSet::new(), stack: vec![fid], bvs: HashMap::new(), float_exact: false, sccs, loop_free, mem: zoni_core::ir::stores(m)[fid as usize], touches: zoni_core::ir::touches_memory(m), contract_depth: 0, returned: "true".into(), return_conds: Default::default(), copies: vec![], regions: vec![], doubles };
    // Parameters.
    let mut env: Env = vec![None; f.locals.len()];
    let mut param_vals = vec![];
    for &p in &f.params {
        let t = f.locals[p as usize].ty.clone();
        let v = cx.fresh(&t, &f.locals[p as usize].name);
        env[p as usize] = Some(v.clone());
        param_vals.push(v);
    }
    let memory = cx.mem.then(|| cx.fresh_memory());
    if cx.mem {
        env.push(memory.clone());
        for v in &param_vals {
            if let SVal::Slice { arr, off, len } = v {
                if arr == MEM {
                    cx.regions.push((off.clone(), len.clone()));
                }
            }
        }
    }
    let entry = env.clone();
    let mut frame = Frame { f, env, entry: entry.clone(), result: None, via: None, ret_ty: f.ret.clone() };
    let mut pre = "true".to_string();
    for r in &f.contract.requires {
        let t = cx.contract_expr(&mut frame, r, &pre.clone(), true).bool();
        cx.assert(&t);
        pre = and(&pre, &t);
    }
    let requires = pre.clone();
    let flows = cx.block(&mut frame, &f.body, "true".into());
    let mut rets = flows.ret;
    if let Some(n) = flows.normal {
        if f.ret == Ty::Unit {
            rets.push((n, SVal::Unit));
        }
    }
    // A `return` after a call that never returns is dead (journal E34).
    rets.retain(|(st, _)| st.reach != "false");
    // One state for all return points: the result is an `ite` over them.
    if !rets.is_empty() && !f.contract.ensures.is_empty() {
        let mut result = rets[0].1.clone();
        let mut sts = vec![rets[0].0.clone()];
        for (st, v) in rets.iter().skip(1) {
            let c = cx.define("Bool", &st.reach, "ret");
            result = ite(&c, v, &result);
            sts.push(St { reach: c, env: st.env.clone() });
        }
        let result = cx.name_val(result, "result");
        let st = cx.merge(sts).expect("a reachable return");
        let mut fr = Frame { f, env: st.env.clone(), entry: entry.clone(), result: Some(result), via: None, ret_ty: f.ret.clone() };
        let written = f.contract.ensures.len() - f.contract.implied.min(f.contract.ensures.len());
        for (i, e) in f.contract.ensures.iter().enumerate() {
            let t = cx.contract_expr(&mut fr, e, &st.reach, true);
            let kind = if i < written {
                ObKind::Ensures(i)
            } else {
                let what = match m.result_errors.iter().find(|(n, _)| n == &f.name) {
                    Some((_, vs)) => format!("error values are variants of `{}`", vs.first().and_then(|v| v.split('.').next()).unwrap_or("the error enum")),
                    None => "frontend fact".to_string(),
                };
                ObKind::Implied(what)
            };
            cx.obs.push(Obligation { kind, span: e.span, via: None, reach: st.reach.clone(), cond: t.bool(), status: Status::Unknown });
        }
    }
    if let Some(u) = cx.unsupported.take() {
        proof.unsupported = Some(u);
        return proof;
    }
    if SHAPE_ERROR.with(|s| s.get()) {
        proof.unsupported = Some("internal: the encoding met a value of an unexpected shape".into());
        return proof;
    }
    proof.assumed = cx.assumed.iter().cloned().collect();
    // Solve.
    let mut z = match z3::Z3::start_with(&opts.z3, opts.timeout_ms, opts.rlimit) {
        Ok(z) => z,
        Err(e) => {
            proof.unsupported = Some(format!("cannot start z3 at {}: {e}", opts.z3));
            return proof;
        }
    };
    let mut obs = std::mem::take(&mut cx.obs);
    dedup(&mut obs);
    let slicer = Slicer::new(&cx.s);
    let none = std::collections::HashSet::new();
    // Vacuity: the precondition (with the facts it depends on) is
    // unsatisfiable. Asked even with no obligation left: one that vanished
    // as dead code must not make the contract look established.
    if requires != "true" {
        z.send("(push 1)");
        z.send(&slicer.slice(&[&requires], &none));
        z.send(&format!("(assert {requires})"));
        proof.vacuous = z.check() == z3::Sat::Unsat;
        z.send("(pop 1)");
    }
    let mut stop_at = None;
    for (i, ob) in obs.iter_mut().enumerate() {
        if opts.early_exit.as_ref().is_some_and(|known| known.iter().any(|(k, s, v)| *k == ob.kind && *s == ob.span && *v == ob.via)) {
            continue;
        }
        if !proof.vacuous && opaque_kind(&ob.kind) {
            // Never sent to Z3: the clause's call is not encoded.
            continue;
        }
        if proof.vacuous || slicer.conjunct_of(&ob.cond, &ob.reach) {
            ob.status = Status::Proved;
            continue;
        }
        // First the obligation's cone of influence; the full context only
        // if that is not enough. Dropping facts is sound: it can only turn
        // a proof into a failure.
        let sliced = slicer.slice(&[&ob.reach, &ob.cond], &none);
        // Before that, without the definitions of inlined callees' return
        // conditions (journal E34). Few obligations need one, and it brings
        // every path of the callee into the query, on which Z3 can give up.
        let lean = slicer.slice(&[&ob.reach, &ob.cond], &cx.return_conds);
        if lean.len() < sliced.len() {
            z.send("(push 1)");
            z.send(&lean);
            z.send(&format!("(assert {})", ob.reach));
            z.send(&format!("(assert (not {}))", ob.cond));
            let answer = z.check();
            z.send("(pop 1)");
            if answer == z3::Sat::Unsat {
                ob.status = Status::Proved;
                continue;
            }
        }
        z.send("(push 1)");
        z.send(&sliced);
        z.send(&format!("(assert {})", ob.reach));
        z.send(&format!("(assert (not {}))", ob.cond));
        let mut answer = z.check();
        if answer == z3::Sat::Sat && sliced.len() < cx.s.len() {
            z.send("(pop 1)");
            z.send("(push 1)");
            z.send(&cx.s);
            z.send(&format!("(assert {})", ob.reach));
            z.send(&format!("(assert (not {}))", ob.cond));
            answer = z.check();
        }
        if answer != z3::Sat::Unsat && opts.stop_at_failure {
            z.send("(pop 1)");
            break;
        }
        ob.status = match answer {
            z3::Sat::Unsat => Status::Proved,
            z3::Sat::Unknown => Status::Unknown,
            z3::Sat::Sat => {
                // Prefer a small counterexample: it is easier to read and to
                // turn into a regression test.
                let mut leaves = vec![];
                for v in &param_vals {
                    int_leaves(v, &mut leaves);
                }
                let small = |b: u32| and_all(leaves.iter().map(|x| format!("(and (<= (- {b}) {x}) (<= {x} {b}))")).collect());
                z.send("(push 1)");
                z.send(&format!("(assert {})", small(16)));
                let mut minimized = z.check() == z3::Sat::Sat;
                if !minimized {
                    z.send("(pop 1)");
                    z.send("(push 1)");
                    z.send(&format!("(assert {})", small(1000)));
                    minimized = z.check() == z3::Sat::Sat;
                }
                let show = |a: &Vec<zoni_interp::Value>| -> Vec<String> {
                    a.iter()
                        .zip(&f.params)
                        .enumerate()
                        .map(|(i, (v, &p))| format!("{} = {}{}", f.locals[p as usize].name, show_typed(m, &f.locals[p as usize].ty, v), shared_with(f, a, i)))
                        .collect()
                };
                if !minimized {
                    z.send("(pop 1)");
                    z.check();
                }
                let mut args = model_args(&mut z, m, f, &param_vals, &memory);
                let mut replayed = args.as_ref().and_then(|a| replay(m, fid, a.clone()));
                if minimized {
                    z.send("(pop 1)");
                    if replayed.is_none() {
                        // The small model may miss the failure; try the original.
                        z.check();
                        if let Some(a) = model_args(&mut z, m, f, &param_vals, &memory) {
                            if let Some(r) = replay(m, fid, a.clone()) {
                                args = Some(a);
                                replayed = Some(r);
                            }
                        }
                    }
                }
                let (shown, replay) = match &args {
                    Some(a) => (show(a), replayed),
                    None => (vec![], None),
                };
                match replay {
                    Some(r) if r.kind_matches(&ob.kind, ob.span, &f.name) => Status::Refuted { args: shown, replay: r },
                    Some(r) => Status::Unproved {
                        args: shown,
                        note: format!("on this input the program first fails with {}, which its own obligation reports", r.failure),
                    },
                    None => Status::Unproved {
                        args: shown,
                        note: "the interpreter does not fail on this input; the proof needs more facts (for loops, an `invariant`)".into(),
                    },
                }
            }
        };
        z.send("(pop 1)");
        if opts.early_exit.is_some() && ob.status != Status::Proved {
            stop_at = Some(i + 1);
            break;
        }
    }
    if let Some(n) = stop_at {
        obs.truncate(n);
    }
    if let Some(d) = &opts.dump {
        let reading = if doubles { " (loop-carried numbers as unknown doubles)" } else { "" };
        let mut text = format!("; ---- {}{reading}\n", f.name);
        text.push_str(&cx.s);
        for o in &obs {
            let _ = writeln!(text, "; obligation: {}\n(push 1)\n(assert {})\n(assert (not {}))\n(check-sat)\n(pop 1)", o.kind.describe(), o.reach, o.cond);
        }
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(d).and_then(|mut fh| std::io::Write::write_all(&mut fh, text.as_bytes()));
    }
    proof.obligations = obs;
    proof
}

/// The facts each symbol depends on, for solving an obligation against only
/// its cone of influence.
struct Slicer<'a> {
    lines: Vec<&'a str>,
    /// Symbols mentioned by each line.
    syms: Vec<Vec<&'a str>>,
    /// The line declaring each symbol and the line defining it, if any.
    decl: HashMap<&'a str, usize>,
    def: HashMap<&'a str, usize>,
    /// Non-definition facts mentioning each symbol.
    facts: HashMap<&'a str, Vec<usize>>,
}

fn symbols(t: &str) -> Vec<&str> {
    t.split(|c: char| c.is_whitespace() || c == '(' || c == ')').filter(|w| w.contains('!')).collect()
}

impl<'a> Slicer<'a> {
    fn new(s: &'a str) -> Slicer<'a> {
        let lines: Vec<&str> = s.lines().collect();
        let mut sl = Slicer { syms: vec![], decl: HashMap::new(), def: HashMap::new(), facts: HashMap::new(), lines: vec![] };
        for (i, l) in lines.iter().enumerate() {
            let syms = symbols(l);
            if let Some(rest) = l.strip_prefix("(declare-const ") {
                if let Some(name) = rest.split_whitespace().next() {
                    sl.decl.insert(name, i);
                }
            } else if let Some(name) = l.strip_prefix("(assert (= ").and_then(|r| r.split_whitespace().next()).filter(|n| n.contains('!') && !sl.def.contains_key(n)) {
                sl.def.insert(name, i);
            } else {
                for &x in &syms {
                    sl.facts.entry(x).or_default().push(i);
                }
            }
            sl.syms.push(syms);
        }
        sl.lines = lines;
        sl
    }

    /// The declarations and facts the terms depend on, in their original
    /// order. The symbols in `free` are left without their definitions.
    fn slice(&self, terms: &[&str], free: &std::collections::HashSet<String>) -> String {
        let mut keep = BTreeSet::new();
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut work: Vec<&str> = terms.iter().flat_map(|t| symbols(t)).collect();
        while let Some(x) = work.pop() {
            if !seen.insert(x) {
                continue;
            }
            let def = self.def.get(x).filter(|_| !free.contains(x));
            let lines = self.decl.get(x).into_iter().chain(def).copied().chain(self.facts.get(x).into_iter().flatten().copied());
            for i in lines {
                if keep.insert(i) {
                    work.extend(self.syms[i].iter().copied());
                }
            }
        }
        let mut out = String::new();
        for i in keep {
            out.push_str(self.lines[i]);
            out.push('\n');
        }
        out
    }

    /// Whether `c` is syntactically one of the conjuncts of `reach`,
    /// looking through named definitions.
    fn conjunct_of(&self, c: &str, reach: &str) -> bool {
        let mut work = vec![reach.to_string()];
        let mut steps = 0;
        while let Some(t) = work.pop() {
            steps += 1;
            if t == c || steps > 64 {
                return t == c;
            }
            if let Some(inner) = t.strip_prefix("(and ").and_then(|r| r.strip_suffix(')')) {
                work.extend(top_level_args(inner));
            } else if let Some(&i) = self.def.get(t.as_str()) {
                let l = self.lines[i];
                if let Some(body) = l.strip_prefix(&format!("(assert (= {t} ")).and_then(|r| r.strip_suffix("))")) {
                    work.push(body.to_string());
                }
            }
        }
        false
    }
}

fn top_level_args(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0;
    let mut cur = String::new();
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if ch.is_whitespace() && depth == 0 {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn dedup(obs: &mut Vec<Obligation>) {
    let mut seen = std::collections::HashSet::new();
    obs.retain(|o| seen.insert((format!("{:?}", o.kind), o.span, o.reach.clone(), o.cond.clone())));
}

// ------------------------------------------------------------------ values

#[derive(Clone, Debug)]
enum SVal {
    Unit,
    Bool(String),
    Int(String),
    /// An IEEE binary64 term.
    F64(String),
    /// An `f64` known to be NaN when `nan` holds and otherwise exactly the
    /// integer `int`, with `lo <= int <= hi` and `|lo|, |hi| <= 2^53`. It is
    /// never `-0`. Arithmetic on these stays in linear integer arithmetic;
    /// they become `Float64` terms only when they meet one.
    Num { nan: String, int: String, lo: i128, hi: i128 },
    Struct(Vec<SVal>),
    Opt(String, Box<SVal>),
    Slice { arr: String, off: String, len: String },
}

impl SVal {
    fn bool(&self) -> String {
        match self {
            SVal::Bool(b) => b.clone(),
            _ => {
                shape_error();
                "false".into()
            }
        }
    }
    fn int(&self) -> String {
        match self {
            SVal::Int(i) => i.clone(),
            _ => {
                shape_error();
                "0".into()
            }
        }
    }
    fn f64(&self) -> String {
        match self {
            SVal::F64(x) => x.clone(),
            SVal::Num { nan, int, lo, hi } => {
                // A small range converts by cases on literals, which needs no
                // integer-to-float circuit.
                let v = if hi - lo <= 256 {
                    let mut t = fp::lit(*hi as f64);
                    for k in (*lo..*hi).rev() {
                        t = format!("(ite (= {int} {}) {} {t})", lit(k), fp::lit(k as f64));
                    }
                    t
                } else {
                    fp::from_int(int)
                };
                match nan.as_str() {
                    "false" => v,
                    _ => format!("(ite {nan} {} {v})", fp::nan()),
                }
            }
            _ => {
                shape_error();
                fp::zero()
            }
        }
    }
}

fn ite(c: &str, a: &SVal, b: &SVal) -> SVal {
    if c == "true" {
        return a.clone();
    }
    if c == "false" {
        return b.clone();
    }
    match (a, b) {
        (SVal::Bool(x), SVal::Bool(y)) => SVal::Bool(if x == y { x.clone() } else { format!("(ite {c} {x} {y})") }),
        (SVal::Int(x), SVal::Int(y)) => SVal::Int(if x == y { x.clone() } else { format!("(ite {c} {x} {y})") }),
        (SVal::F64(x), SVal::F64(y)) => SVal::F64(if x == y { x.clone() } else { format!("(ite {c} {x} {y})") }),
        (SVal::Num { nan: n1, int: i1, lo: l1, hi: h1 }, SVal::Num { nan: n2, int: i2, lo: l2, hi: h2 }) => SVal::Num {
            nan: if n1 == n2 { n1.clone() } else { format!("(ite {c} {n1} {n2})") },
            int: if i1 == i2 { i1.clone() } else { format!("(ite {c} {i1} {i2})") },
            lo: *l1.min(l2),
            hi: *h1.max(h2),
        },
        (SVal::Num { .. } | SVal::F64(_), SVal::Num { .. } | SVal::F64(_)) => SVal::F64(format!("(ite {c} {} {})", a.f64(), b.f64())),
        (SVal::Struct(xs), SVal::Struct(ys)) => SVal::Struct(xs.iter().zip(ys).map(|(x, y)| ite(c, x, y)).collect()),
        (SVal::Opt(sx, vx), SVal::Opt(sy, vy)) => {
            SVal::Opt(if sx == sy { sx.clone() } else { format!("(ite {c} {sx} {sy})") }, Box::new(ite(c, vx, vy)))
        }
        (SVal::Slice { arr: a1, off: o1, len: l1 }, SVal::Slice { arr: a2, off: o2, len: l2 }) => SVal::Slice {
            arr: if a1 == a2 {
                a1.clone()
            } else {
                // In one function, byte slices are all in memory or none is.
                if a1 == MEM || a2 == MEM {
                    shape_error();
                }
                format!("(ite {c} {a1} {a2})")
            },
            off: if o1 == o2 { o1.clone() } else { format!("(ite {c} {o1} {o2})") },
            len: if l1 == l2 { l1.clone() } else { format!("(ite {c} {l1} {l2})") },
        },
        (SVal::Unit, SVal::Unit) => SVal::Unit,
        _ => {
            shape_error();
            a.clone()
        }
    }
}

/// A conjunction with `false` is `false`: the exit of a `while true` must be
/// seen as dead (`merge`, `inline`), or its unknown values are joined with
/// the real ones.
fn and(a: &str, b: &str) -> String {
    if a == "false" || b == "false" {
        return "false".into();
    }
    if a == "true" {
        return b.into();
    }
    if b == "true" {
        return a.into();
    }
    format!("(and {a} {b})")
}

fn and_all(v: Vec<String>) -> String {
    let v: Vec<String> = v.into_iter().filter(|s| s != "true").collect();
    match v.len() {
        0 => "true".into(),
        1 => v[0].clone(),
        _ => format!("(and {})", v.join(" ")),
    }
}

fn or_all(v: Vec<String>) -> String {
    let v: Vec<String> = v.into_iter().filter(|s| s != "false").collect();
    match v.len() {
        0 => "false".into(),
        1 => v[0].clone(),
        _ => format!("(or {})", v.join(" ")),
    }
}

fn or(a: &str, b: &str) -> String {
    if a == "false" {
        return b.into();
    }
    if b == "false" {
        return a.into();
    }
    format!("(or {a} {b})")
}

fn not(a: &str) -> String {
    match a {
        "true" => "false".into(),
        "false" => "true".into(),
        _ => format!("(not {a})"),
    }
}

fn is_f64_lit(e: &Expr, p: impl Fn(f64) -> bool) -> bool {
    matches!(e.kind, ExprKind::Lit(Lit::F64(v)) if p(v))
}

fn lit(v: i128) -> String {
    if v < 0 { format!("(- {})", -v) } else { v.to_string() }
}

fn in_range(t: IntTy, x: &str) -> String {
    format!("(and (<= {} {x}) (<= {x} {}))", lit(t.min_value()), lit(t.max_value()))
}

const MAX_SLICE: i128 = (1i128 << 53) - 1;

// ------------------------------------------------------------------ execution

/// The values of a function's locals. While memory is modelled (`Cx::mem`),
/// one more follows: the bytes memory holds (`Cx::memory`), which merges at
/// joins and is havocked and restored like any local.
type Env = Vec<Option<SVal>>;

/// The `arr` of a byte slice that lives in memory: its elements are read
/// from `Cx::memory` at the time of the read. Never part of a term.
const MEM: &str = "@mem";

/// Memory's contents as an environment entry.
fn mem_val(term: String) -> SVal {
    SVal::Slice { arr: term, off: "0".into(), len: "0".into() }
}

#[derive(Clone)]
struct St {
    reach: String,
    env: Env,
}

#[derive(Default)]
struct Flows {
    normal: Option<St>,
    brk: Vec<St>,
    cont: Vec<St>,
    ret: Vec<(St, SVal)>,
}

struct Frame<'m> {
    f: &'m Function,
    env: Env,
    entry: Env,
    result: Option<SVal>,
    via: Option<String>,
    ret_ty: Ty,
}

struct Cx<'m> {
    m: &'m Module,
    /// Declarations and facts.
    s: String,
    n: u32,
    obs: Vec<Obligation>,
    unsupported: Option<String>,
    inline_depth: u32,
    assumed: BTreeSet<String>,
    stack: Vec<FnId>,
    /// Integer names defined from a bit-vector term (see `bv_of`).
    bvs: HashMap<String, String>,
    /// Set while a callee's ensures is assumed at a call. The callee proved
    /// the clause in IEEE arithmetic, so an exact-integer sum that could pass
    /// 2^53 is computed in floating point there: its exactness obligation
    /// would otherwise be dropped with the clause's other obligations.
    float_exact: bool,
    /// Call-graph components (`zoni_core::ir::call_sccs`), for `decreases`.
    sccs: Vec<usize>,
    /// `zoni_core::ir::loop_free`: calls that always return or trap.
    loop_free: Vec<bool>,
    /// The function under proof can store into memory (itself or through
    /// calls), so byte slices are views of it.
    mem: bool,
    /// `zoni_core::ir::touches_memory`: calls after which memory may hold
    /// other bytes.
    touches: Vec<bool>,
    /// Above zero while a contract clause, invariant or measure is
    /// evaluated. Those are never executed, so a call in one cannot assume
    /// the callee's `ensures`: for a callee that never returns (or always
    /// traps) it holds vacuously, and assuming it would make everything
    /// after it vacuous too.
    contract_depth: u32,
    /// The calls evaluated so far in the current statement returned: the
    /// disjunction of the return points' reach conditions of each callee
    /// inlined since the statement began (`"true"` when there is none).
    /// Code after a call runs only if the call returned, so every
    /// obligation is checked under it (`ob`), and the statement's
    /// continuation is conditioned on it (`take_returned`). Only calls that
    /// are executed add to it: never one in a contract clause, invariant or
    /// measure (`contract_depth > 0`). An inlined call adds its return
    /// points' reach; a modular call to a callee with an `ensures` adds a
    /// fresh condition under which (with the callee's `requires`) that
    /// `ensures` is assumed; a modular call without one (recursion, the
    /// inlining depth) adds nothing. A branch of `?:`, `&&` or `||` adds
    /// only under its own condition. See journal E34.
    returned: String,
    /// The symbols that name inlined calls' return conditions. A proof is
    /// tried without their definitions first (`prove_function`).
    return_conds: std::collections::HashSet<String>,
    /// The copies made in memory so far (`Cx::copy`), and the address and
    /// length of every region known to exist: the parameters' and theirs.
    copies: Vec<MemCopy>,
    regions: Vec<(String, String)>,
    /// Read loop-carried `number`s and double arithmetic as unknown doubles
    /// (`prove_reading`).
    doubles: bool,
}

/// `after` is `before` with the `len` bytes at `from` copied to `at`.
#[derive(Clone)]
struct MemCopy {
    before: String,
    after: String,
    from: String,
    at: String,
    len: String,
}

/// A termination measure as the prover reads it: one value per clause, an
/// `SVal::Int` for an integer clause, an `SVal::Num` (exact-integer shadow)
/// or `SVal::F64` for a `number` clause; and `exact`, the condition under
/// which that reading is the clause's value: every exact-integer step in it
/// stayed within 2^53 (the `Exact` conditions its evaluation produced).
/// Outside `exact`, a `Num` reading is the mathematical result, which the
/// interpreter's IEEE evaluation need not equal.
struct Measure {
    vals: Vec<SVal>,
    exact: String,
}

/// One clause of `before`: a non-negative value.
fn measure_nonneg(b: &SVal) -> String {
    match b {
        SVal::Int(y) => format!("(>= {y} 0)"),
        SVal::Num { nan, int, .. } => and(&not(nan), &format!("(>= {int} 0)")),
        // `fp.geq` is false for NaN and true for -0.
        SVal::F64(x) => format!("(fp.geq {x} {})", fp::zero()),
        _ => {
            shape_error();
            "false".into()
        }
    }
}

/// One clause, `after` against `before`: (smaller, equal), comparing values.
fn measure_cmp(a: &SVal, b: &SVal) -> (String, String) {
    match (a, b) {
        (SVal::Int(x), SVal::Int(y)) => (format!("(< {x} {y})"), format!("(= {x} {y})")),
        (SVal::Num { nan: na, int: x, .. }, SVal::Num { nan: nb, int: y, .. }) => {
            let ok = and(&not(na), &not(nb));
            (and(&ok, &format!("(< {x} {y})")), and(&ok, &format!("(= {x} {y})")))
        }
        (SVal::Num { .. } | SVal::F64(_), SVal::Num { .. } | SVal::F64(_)) => {
            let (x, y) = (a.f64(), b.f64());
            (format!("(fp.lt {x} {y})"), format!("(fp.eq {x} {y})"))
        }
        _ => {
            shape_error();
            ("false".into(), "false".into())
        }
    }
}

/// `after <lex before`, with `before` non-negative: a termination measure
/// got smaller in a well-founded order (given `measure_integer`).
fn measure_lt(before: &Measure, after: &Measure) -> String {
    let (before, after) = (&before.vals, &after.vals);
    if before.is_empty() || before.len() != after.len() {
        return "false".into();
    }
    let mut lt = "false".to_string();
    for k in (0..before.len()).rev() {
        let (less, equal) = measure_cmp(&after[k], &before[k]);
        lt = or(&less, &and(&equal, &lt));
    }
    let nonneg: Vec<String> = before.iter().map(measure_nonneg).collect();
    and(&and_all(nonneg), &lt)
}

/// Both readings are the clauses' values, and each clause of `before` is an
/// integer (for a `number`: not NaN, finite and integral). With
/// `measure_lt`, the values before then form a descending chain in the
/// lexicographic order on tuples of natural numbers, which is well-founded.
fn measure_integer(before: &Measure, after: &Measure) -> String {
    let mut parts = vec![before.exact.clone(), after.exact.clone()];
    for b in &before.vals {
        match b {
            SVal::Num { nan, .. } => parts.push(not(nan)),
            SVal::F64(x) => parts.push(fp::is_integral(x)),
            _ => {}
        }
    }
    and_all(parts)
}

impl<'m> Cx<'m> {
    /// A termination measure's reading (`Measure`). Its well-definedness
    /// is not an obligation: any total reading of its clauses is a valid
    /// measure, and the compiled code never evaluates it. But a `number`
    /// clause is compared by its IEEE value, as the interpreter evaluates
    /// it, so the `Exact` conditions of its exact-integer steps are kept, in
    /// `exact`, for `measure_integer` (journal E32).
    fn measure(&mut self, fr: &mut Frame, dec: &[Expr], reach: &str) -> Measure {
        let mut vals = vec![];
        let mut exact = vec![];
        let memory = self.memory(fr);
        for d in dec {
            let before = self.obs.len();
            self.contract_depth += 1;
            let v = self.expr_m(fr, d, reach, true);
            self.contract_depth -= 1;
            for o in self.obs.drain(before..) {
                if o.kind == ObKind::Exact {
                    exact.push(format!("(=> {} {})", o.reach, o.cond));
                }
            }
            let v = match (&d.ty, v) {
                (Ty::Int(_), v) => SVal::Int(self.define("Int", &v.int(), "measure")),
                (Ty::F64, v @ (SVal::Num { .. } | SVal::F64(_))) => self.name_val(v, "measure"),
                (_, v) => {
                    shape_error();
                    v
                }
            };
            vals.push(v);
        }
        self.set_memory(fr, memory);
        Measure { vals, exact: and_all(exact) }
    }

    /// Memory's contents at this point, if it is modelled.
    fn memory(&self, fr: &Frame) -> Option<SVal> {
        if self.mem { fr.env.last().cloned().flatten() } else { None }
    }

    fn set_memory(&self, fr: &mut Frame, m: Option<SVal>) {
        if self.mem {
            *fr.env.last_mut().expect("memory entry") = m;
        }
    }

    /// Memory about which nothing is known.
    fn fresh_memory(&mut self) -> SVal {
        mem_val(self.sym("(Array Int Int)", "memory"))
    }

    /// The array a slice's elements are read from now.
    fn contents(&self, fr: &Frame, arr: &str) -> String {
        if arr != MEM {
            return arr.to_string();
        }
        match self.memory(fr) {
            Some(SVal::Slice { arr, .. }) => arr,
            _ => {
                shape_error();
                "((as const (Array Int Int)) 0)".into()
            }
        }
    }

    /// Whether a byte slice or vector is modelled as a view of memory.
    fn in_memory(&self, elem: &Ty) -> bool {
        self.mem && *elem == Ty::Int(IntTy::U8)
    }

    /// `slice[index] = value` where `ok` holds, at index `k`.
    fn store(&mut self, fr: &mut Frame, s: &SVal, ok: &str, k: &str, v: &str) {
        let SVal::Slice { arr, off, .. } = s else {
            shape_error();
            return;
        };
        let Some(SVal::Slice { arr: now, .. }) = self.memory(fr).filter(|_| arr == MEM) else {
            shape_error();
            return;
        };
        let t = format!("(ite {ok} (store {now} (+ {off} {k}) {v}) {now})");
        let m = self.define("(Array Int Int)", &t, "memory");
        self.set_memory(fr, Some(mem_val(m)));
    }

    /// A copy of byte slice `s`, in memory of its own: above every region
    /// in `regions`, as if memory were handed out upwards from the
    /// parameters. (Addresses cannot be observed, so any order that keeps
    /// new memory apart from what exists will do; a slice whose address is
    /// not in `regions`, as one a loop havocked, is just not known to be
    /// apart.) What memory holds afterwards is stated where it is read
    /// (`read`), not with a quantifier or a `lambda`, which make Z3 give up
    /// on satisfiable queries.
    fn copy(&mut self, fr: &mut Frame, s: &SVal) -> SVal {
        let (SVal::Slice { arr, off, len }, Some(SVal::Slice { arr: before, .. })) = (s, self.memory(fr)) else {
            shape_error();
            return s.clone();
        };
        if arr != MEM {
            shape_error();
        }
        let from = self.define("Int", off, "copied.at");
        let len = self.define("Int", len, "copy.length");
        let at = self.sym("Int", "copy.at");
        for (o, l) in self.regions.clone() {
            self.assert(&format!("(<= (+ {o} {l}) {at})"));
        }
        self.regions.push((at.clone(), len.clone()));
        let SVal::Slice { arr: after, .. } = self.fresh_memory() else { unreachable!("memory is a slice") };
        self.copies.push(MemCopy { before, after: after.clone(), from, at: at.clone(), len: len.clone() });
        self.set_memory(fr, Some(mem_val(after)));
        SVal::Slice { arr: MEM.into(), off: at, len }
    }

    /// The element of `arr` at `at`. For memory, also states what each copy
    /// made so far left at that address: the copied byte within the copy,
    /// and what was there before outside it. Those are instances of the
    /// copy's definition, so they hold wherever they are stated.
    fn read(&mut self, fr: &Frame, arr: &str, at: &str) -> String {
        let now = self.contents(fr, arr);
        if arr == MEM && !self.copies.is_empty() {
            let at = self.define("Int", at, "at");
            // The addresses whose bytes matter, latest copy first: a byte
            // of a copy leads to the byte it was copied from.
            let mut addrs = vec![at.clone()];
            for i in (0..self.copies.len()).rev() {
                let MemCopy { before, after, from, at: to, len } = self.copies[i].clone();
                for k in 0..addrs.len() {
                    let x = addrs[k].clone();
                    let source = self.define("Int", &format!("(+ {from} (- {x} {to}))"), "source");
                    self.assert(&format!("(= (select {after} {x}) (ite (and (<= {to} {x}) (< {x} (+ {to} {len}))) (select {before} {source}) (select {before} {x})))"));
                    // Beyond a few copies of copies, less is known.
                    if addrs.len() < 8 {
                        addrs.push(source);
                    }
                }
            }
            return format!("(select {now} {at})");
        }
        format!("(select {now} {at})")
    }

    fn unsupported(&mut self, why: impl Into<String>) {
        if self.unsupported.is_none() {
            self.unsupported = Some(why.into());
        }
    }

    /// `x` as a bit-vector: the bit-vector it was computed from, when it
    /// came out of a bitwise operation, so chains stay in bit-vectors.
    fn bv_of(&mut self, t: IntTy, x: &str) -> String {
        match self.bvs.get(x) {
            Some(b) => b.clone(),
            None => to_bv(t, x),
        }
    }

    fn int_of_bv(&mut self, t: IntTy, b: &str) -> SVal {
        let b = self.define(&format!("(_ BitVec {})", t.bits()), b, "bv");
        let i = self.define("Int", &from_bv(t, &b), "i");
        self.bvs.insert(i.clone(), b);
        SVal::Int(i)
    }

    /// A shift by a constant `k < bits`, wrapping like the interpreter.
    /// An integer converted to `f64`. Exact (no rounding) when the type's
    /// range is within 2^53. In a clause, or a callee inlined from one, the
    /// value can be out of its type's range, where the interpreter rounds:
    /// there the exact form needs an `Exact` obligation, and the value's
    /// bounds are not the type's. An element read (`in_type`) keeps the
    /// type's bounds: every read already assumes its element is in range.
    #[allow(clippy::too_many_arguments)]
    fn int_to_num_at(&mut self, fr: &Frame, sp: Span, reach: &str, math: bool, in_type: bool, nan: &str, x: &str, t: IntTy) -> SVal {
        let v = int_to_num(nan, x, t);
        if in_type || !(math || self.contract_depth > 0) {
            return v;
        }
        match v {
            SVal::Num { nan, int, .. } => {
                let exact = format!("(and (<= {} {int}) (<= {int} {EXACT}))", -EXACT);
                self.ob(fr, ObKind::Exact, sp, reach, or(&nan, &exact));
                SVal::Num { nan, int, lo: -EXACT, hi: EXACT }
            }
            v => v,
        }
    }

    fn shift_bv(&mut self, t: IntTy, left: bool, x: &str, k: i128) -> SVal {
        let b = self.bv_of(t, x);
        let n = t.bits();
        let f = if left { "bvshl" } else if t.signed() { "bvashr" } else { "bvlshr" };
        self.int_of_bv(t, &format!("({f} {b} (_ bv{k} {n}))"))
    }

    fn assert(&mut self, t: &str) {
        if t != "true" {
            let _ = writeln!(self.s, "(assert {t})");
        }
    }

    fn sym(&mut self, sort: &str, hint: &str) -> String {
        self.n += 1;
        let clean: String = hint.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
        let name = format!("{clean}!{}", self.n);
        let _ = writeln!(self.s, "(declare-const {name} {sort})");
        name
    }

    /// Name a term so later uses stay small.
    fn define(&mut self, sort: &str, t: &str, hint: &str) -> String {
        if !t.contains(' ') {
            return t.to_string();
        }
        let n = self.sym(sort, hint);
        self.assert(&format!("(= {n} {t})"));
        n
    }

    fn name_val(&mut self, v: SVal, hint: &str) -> SVal {
        match v {
            SVal::Int(t) => SVal::Int(self.define("Int", &t, hint)),
            SVal::Bool(t) => SVal::Bool(self.define("Bool", &t, hint)),
            SVal::F64(t) => SVal::F64(self.define(fp::SORT, &t, hint)),
            SVal::Num { nan, int, lo, hi } => SVal::Num { nan: self.define("Bool", &nan, hint), int: self.define("Int", &int, hint), lo, hi },
            SVal::Struct(fs) => SVal::Struct(fs.into_iter().map(|x| self.name_val(x, hint)).collect()),
            SVal::Opt(s, v) => {
                let s = self.define("Bool", &s, hint);
                SVal::Opt(s, Box::new(self.name_val(*v, hint)))
            }
            SVal::Slice { arr, off, len } => {
                let arr = self.define("(Array Int Int)", &arr, hint);
                let off = self.define("Int", &off, hint);
                let len = self.define("Int", &len, hint);
                SVal::Slice { arr, off, len }
            }
            SVal::Unit => SVal::Unit,
        }
    }

    /// A fresh value of type `t` with its type's facts.
    fn fresh(&mut self, t: &Ty, hint: &str) -> SVal {
        self.fresh_with(t, hint, true)
    }

    /// A fresh value of type `t`. Without `ranged`, integers are not
    /// assumed to fit their type: a call in a contract clause can pass
    /// mathematical (out-of-range) arguments, and the callee's result can
    /// be out of range too (`fn h(y: u8) -> u8 { y }` with `h(x + 1)`).
    fn fresh_with(&mut self, t: &Ty, hint: &str, ranged: bool) -> SVal {
        match t {
            Ty::Unit => SVal::Unit,
            Ty::Bool => SVal::Bool(self.sym("Bool", hint)),
            Ty::Int(it) => {
                let x = self.sym("Int", hint);
                if ranged {
                    self.assert(&in_range(*it, &x));
                }
                SVal::Int(x)
            }
            Ty::F64 => SVal::F64(self.sym(fp::SORT, hint)),
            Ty::Struct(id) => {
                let fields = self.m.structs[*id as usize].fields.clone();
                SVal::Struct(fields.iter().map(|(n, ft)| self.fresh_with(ft, &format!("{hint}.{n}"), ranged)).collect())
            }
            Ty::Option(inner) => {
                let s = self.sym("Bool", &format!("{hint}.some"));
                let v = self.fresh_with(inner, hint, ranged);
                SVal::Opt(s, Box::new(v))
            }
            Ty::Slice(e) | Ty::Vec(e) => {
                if !matches!(**e, Ty::Int(_)) {
                    self.unsupported(format!("slices of {e} are not supported by the prover yet"));
                }
                let (arr, off) = if self.in_memory(e) {
                    // Anywhere, so possibly overlapping any other slice.
                    (MEM.to_string(), self.sym("Int", &format!("{hint}.at")))
                } else {
                    (self.sym("(Array Int Int)", hint), "0".to_string())
                };
                let len = self.sym("Int", &format!("{hint}.len"));
                self.assert(&format!("(and (<= 0 {len}) (<= {len} {MAX_SLICE}))"));
                SVal::Slice { arr, off, len }
            }
        }
    }

    fn default(&self, t: &Ty) -> SVal {
        match t {
            Ty::Unit => SVal::Unit,
            Ty::Bool => SVal::Bool("false".into()),
            Ty::Int(_) => SVal::Int("0".into()),
            Ty::F64 => num_lit(0),
            Ty::Struct(id) => SVal::Struct(self.m.structs[*id as usize].fields.iter().map(|(_, ft)| self.default(ft)).collect()),
            Ty::Option(inner) => SVal::Opt("false".into(), Box::new(self.default(inner))),
            Ty::Slice(e) | Ty::Vec(e) if self.in_memory(e) => SVal::Slice { arr: MEM.into(), off: "0".into(), len: "0".into() },
            Ty::Slice(_) | Ty::Vec(_) => SVal::Slice { arr: "((as const (Array Int Int)) 0)".into(), off: "0".into(), len: "0".into() },
        }
    }

    fn ob(&mut self, fr: &Frame, kind: ObKind, span: Span, reach: &str, cond: String) {
        if cond == "true" || reach == "false" {
            return;
        }
        // Evaluation reached this point only if the calls before it in the
        // statement returned.
        let reach = and(reach, &self.returned);
        self.obs.push(Obligation { kind, span, via: fr.via.clone(), reach, cond, status: Status::Unknown });
    }

    /// The statement's reach after its expressions ran: `reach` and the
    /// calls in them returned. Resets `returned` for the next statement.
    fn take_returned(&mut self, reach: &str) -> String {
        let r = std::mem::replace(&mut self.returned, "true".into());
        and(reach, &r)
    }

    /// `returned` after a branch point: `inside` where `c` holds and
    /// `outside` where it does not. For `?:` these are the two branches'
    /// `returned`; for `&&` and `||`, the right operand's and the value
    /// before it, so what the right operand's calls add counts only where
    /// it ran. Both extend the `returned` from before the branch point.
    fn join_returned(&mut self, c: &str, inside: String, outside: String) {
        self.returned = if inside == outside {
            inside
        } else {
            let t = format!("(ite {c} {inside} {outside})");
            self.define("Bool", &t, "returned")
        };
    }

    // ---- statements

    fn block(&mut self, fr: &mut Frame, b: &Block, reach: String) -> Flows {
        let mut flows = Flows::default();
        let mut cur = Some(St { reach, env: fr.env.clone() });
        for s in b {
            let Some(st) = cur.take() else { break };
            fr.env = st.env;
            let mut fl = self.stmt(fr, s, st.reach);
            flows.brk.append(&mut fl.brk);
            flows.cont.append(&mut fl.cont);
            flows.ret.append(&mut fl.ret);
            cur = fl.normal;
        }
        flows.normal = cur;
        flows
    }

    fn merge(&mut self, sts: Vec<St>) -> Option<St> {
        let mut it = sts.into_iter().filter(|s| s.reach != "false");
        let first = it.next()?;
        let mut acc = first;
        for s in it {
            let c = self.define("Bool", &s.reach, "join");
            let env = acc
                .env
                .iter()
                .zip(&s.env)
                .map(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => Some(ite(&c, b, a)),
                    (a, None) => a.clone(),
                    (None, b) => b.clone(),
                })
                .collect();
            acc = St { reach: or(&acc.reach, &c), env };
        }
        // Name merged values to keep terms small.
        let env = acc.env.into_iter().map(|v| v.map(|v| self.name_val(v, "v"))).collect();
        let reach = self.define("Bool", &acc.reach, "reach");
        Some(St { reach, env })
    }

    fn stmt(&mut self, fr: &mut Frame, s: &Stmt, reach: String) -> Flows {
        let mut out = Flows::default();
        if self.returned != "true" {
            // A statement's calls are taken into its continuation before the
            // next statement begins; anything else is a bug in this file.
            self.unsupported("internal: a call's return condition outlived its statement");
            self.returned = "true".into();
        }
        match &s.kind {
            StmtKind::Let { var, init } | StmtKind::Assign { var, value: init } => {
                let v = self.expr(fr, init, &reach);
                fr.env[*var as usize] = Some(v);
                let reach = self.take_returned(&reach);
                out.normal = Some(St { reach, env: fr.env.clone() });
            }
            StmtKind::AssignField { var, path, value } => {
                let v = self.expr(fr, value, &reach);
                let cur = fr.env[*var as usize].clone().unwrap_or(SVal::Unit);
                fr.env[*var as usize] = Some(set_path(cur, path, v));
                let reach = self.take_returned(&reach);
                out.normal = Some(St { reach, env: fr.env.clone() });
            }
            StmtKind::JsStore { slice, index, value } => {
                let s = self.expr(fr, slice, &reach);
                let i = self.expr(fr, index, &reach);
                let v = self.expr(fr, value, &reach).int();
                let SVal::Slice { len, .. } = &s else {
                    shape_error();
                    return out;
                };
                let (ok, k) = match &i {
                    SVal::Int(i) => (format!("(and (<= 0 {i}) (< {i} {len}))"), i.clone()),
                    i => self.js_index(i, len),
                };
                // Memory holds bytes: a read of it asserts so. A value that
                // is not one (a cast that failed: its own obligation, and
                // not reached at run time) must not make that assertion
                // false, or it would prove the obligation.
                let v = format!("(mod {v} 256)");
                self.store(fr, &s, &ok, &k, &v);
                let reach = self.take_returned(&reach);
                out.normal = Some(St { reach, env: fr.env.clone() });
            }
            StmtKind::Expr(e) => {
                self.expr(fr, e, &reach);
                let reach = self.take_returned(&reach);
                out.normal = Some(St { reach, env: fr.env.clone() });
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.expr(fr, e, &reach),
                    None => SVal::Unit,
                };
                let reach = self.take_returned(&reach);
                out.ret.push((St { reach, env: fr.env.clone() }, v));
            }
            StmtKind::Break => out.brk.push(St { reach, env: fr.env.clone() }),
            StmtKind::Continue => out.cont.push(St { reach, env: fr.env.clone() }),
            StmtKind::If { cond, then_, else_ } => {
                let c = self.expr(fr, cond, &reach).bool();
                let c = self.define("Bool", &c, "cond");
                let reach = self.take_returned(&reach);
                let saved = fr.env.clone();
                let mut t = self.block(fr, then_, and(&reach, &c));
                fr.env = saved;
                let mut e = self.block(fr, else_, and(&reach, &not(&c)));
                out.brk.append(&mut t.brk);
                out.brk.append(&mut e.brk);
                out.cont.append(&mut t.cont);
                out.cont.append(&mut e.cont);
                out.ret.append(&mut t.ret);
                out.ret.append(&mut e.ret);
                let joins: Vec<St> = t.normal.into_iter().chain(e.normal).collect();
                out.normal = self.merge(joins);
                if let Some(n) = &out.normal {
                    fr.env = n.env.clone();
                }
            }
            StmtKind::While { cond, body, step, inv, dec } => {
                // Entry: the invariant holds.
                for i in inv {
                    let t = self.contract_expr(fr, i, &reach, true).bool();
                    self.ob(fr, ObKind::InvariantEntry, i.span, &reach, t);
                }
                // Havoc what the loop writes, including through calls in its
                // condition.
                let mut written = BTreeSet::new();
                writes(body, self.m, &mut written);
                writes(step, self.m, &mut written);
                expr_writes(cond, self.m, &mut written);
                // A `number` that enters the loop as an exact integer stays
                // one at the head if every back edge brings one (checked below).
                let mut nums = vec![];
                for v in &written {
                    let t = fr.f.locals[*v as usize].ty.clone();
                    let name = fr.f.locals[*v as usize].name.clone();
                    if t == Ty::F64 && !self.doubles && matches!(fr.env[*v as usize], Some(SVal::Num { .. })) {
                        let nan = self.sym("Bool", &format!("{name}.nan"));
                        let int = self.sym("Int", &name);
                        self.assert(&format!("(and (<= (- {EXACT}) {int}) (<= {int} {EXACT}))"));
                        fr.env[*v as usize] = Some(SVal::Num { nan, int, lo: -EXACT, hi: EXACT });
                        nums.push(*v);
                        continue;
                    }
                    fr.env[*v as usize] = Some(self.fresh(&t, &name));
                }
                if self.mem && (self.block_touches(body) || self.block_touches(step) || self.expr_touches(cond)) {
                    let m = self.fresh_memory();
                    self.set_memory(fr, Some(m));
                }
                let mut head = reach.clone();
                for i in inv {
                    let t = self.contract_expr(fr, i, &reach, false).bool();
                    head = and(&head, &t);
                }
                let head = self.define("Bool", &head, "head");
                // The measure at the head, before the condition runs: a
                // condition with side effects is part of the iteration.
                let m0 = if dec.is_empty() { None } else { Some(self.measure(fr, dec, &head)) };
                let c = self.expr(fr, cond, &head).bool();
                let c = self.define("Bool", &c, "loop");
                // The body and the exit both follow the condition's calls.
                let head = self.take_returned(&head);
                let head_env = fr.env.clone();
                let mut b = self.block(fr, body, and(&head, &c));
                let mut to_step: Vec<St> = b.normal.take().into_iter().collect();
                to_step.append(&mut b.cont);
                let mut step_brk = vec![];
                if let Some(st) = self.merge(to_step) {
                    fr.env = st.env.clone();
                    let mut after = self.block(fr, step, st.reach);
                    // A `break` in the step leaves the loop (a lowered
                    // `do … while`); a `continue` goes back to the head, as in
                    // the interpreter.
                    step_brk.append(&mut after.brk);
                    let mut back: Vec<St> = after.normal.take().into_iter().collect();
                    back.append(&mut after.cont);
                    if let Some(a) = self.merge(back) {
                        fr.env = a.env.clone();
                        for v in &nums {
                            if let Some(x @ SVal::F64(_)) = &fr.env[*v as usize] {
                                let f = x.f64();
                                let ok = format!(
                                    "(or (fp.isNaN {f}) (and {} (not (and (fp.isZero {f}) (fp.isNegative {f}))) (fp.leq (fp.abs {f}) {})))",
                                    fp::is_integral(&f),
                                    fp::lit(EXACT as f64)
                                );
                                self.ob(fr, ObKind::Exact, s.span, &a.reach, ok);
                            }
                        }
                        for i in inv {
                            let t = self.contract_expr(fr, i, &a.reach, true).bool();
                            self.ob(fr, ObKind::InvariantPreserved, i.span, &a.reach, t);
                        }
                        if let Some(m0) = &m0 {
                            let m1 = self.measure(fr, dec, &a.reach);
                            self.ob(fr, ObKind::MeasureInteger, dec[0].span, &a.reach, measure_integer(m0, &m1));
                            self.ob(fr, ObKind::Decreases, dec[0].span, &a.reach, measure_lt(m0, &m1));
                        }
                    }
                    out.ret.extend(after.ret);
                }
                out.ret.append(&mut b.ret);
                let mut exits = vec![St { reach: and(&head, &not(&c)), env: head_env }];
                exits.append(&mut b.brk);
                exits.append(&mut step_brk);
                out.normal = self.merge(exits);
                if let Some(n) = &out.normal {
                    fr.env = n.env.clone();
                }
            }
        }
        out
    }

    /// Whether running `b` may change memory (`touches_memory`).
    fn block_touches(&self, b: &Block) -> bool {
        let mut t = false;
        walk_block_stmts(b, &mut |s| t |= matches!(s.kind, StmtKind::JsStore { .. }));
        walk_block_exprs(b, &mut |e| t |= self.node_touches(e));
        t
    }

    fn expr_touches(&self, e: &Expr) -> bool {
        let mut t = false;
        walk_expr(e, &mut |x| t |= self.node_touches(x));
        t
    }

    fn node_touches(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Call(g, _) => self.touches[*g as usize],
            ExprKind::Intrinsic(Intrinsic::SliceToVec, _) => true,
            _ => false,
        }
    }

    /// `JsIndex`'s test for a `number` index: whether it names an element
    /// of a slice of length `len`, and which.
    fn js_index(&mut self, i: &SVal, len: &str) -> (String, String) {
        match i {
            SVal::Num { nan, int, .. } => (format!("(and {} (<= 0 {int}) (< {int} {len}))", not(nan)), int.clone()),
            v => {
                let x = self.define(fp::SORT, &v.f64(), "idx");
                fp::index(&x, len)
            }
        }
    }

    // ---- contract expressions: mathematical integers, no obligations

    /// Evaluate a contract clause under `reach`. With `check`, everything
    /// that could make the clause fail to evaluate (division by zero, an
    /// index out of bounds, `unwrap` of `None`, a callee precondition, ...)
    /// becomes a well-definedness obligation. Without it (clauses that are
    /// only assumed), those obligations are dropped: they are proved where
    /// the clause is checked. The exception is `Exact`. A clause is proved of
    /// the values it has there, and here the same `number` may be read as an
    /// integer where there it was a double: `n + 2^53 === 2^53` is true of
    /// the double 1 and says `n === 0` of an integer. So the clause is known
    /// only where the reading here is exact.
    fn contract_expr(&mut self, fr: &mut Frame, e: &Expr, reach: &str, check: bool) -> SVal {
        let before = self.obs.len();
        self.contract_depth += 1;
        // A clause changes no memory the program sees (Core rejects one that
        // calls a function that stores); a copy made in it is gone after it.
        let memory = self.memory(fr);
        let v = self.expr_m(fr, e, reach, true);
        self.set_memory(fr, memory);
        self.contract_depth -= 1;
        if check {
            for o in &mut self.obs[before..] {
                let k = std::mem::replace(&mut o.kind, ObKind::Bounds);
                o.kind = ObKind::WellDefined(Box::new(k));
            }
        } else {
            let exact: Vec<String> = self
                .obs
                .drain(before..)
                .filter(|o| {
                    let mut k = &o.kind;
                    while let ObKind::WellDefined(inner) = k {
                        k = inner;
                    }
                    *k == ObKind::Exact
                })
                .map(|o| format!("(=> {} {})", o.reach, o.cond))
                .collect();
            if let (false, SVal::Bool(t)) = (exact.is_empty(), &v) {
                let t = format!("(=> {} {t})", and_all(exact));
                return SVal::Bool(self.define("Bool", &t, "clause"));
            }
        }
        v
    }

    fn expr(&mut self, fr: &mut Frame, e: &Expr, reach: &str) -> SVal {
        self.expr_m(fr, e, reach, false)
    }

    fn expr_m(&mut self, fr: &mut Frame, e: &Expr, reach: &str, math: bool) -> SVal {
        let sp = e.span;
        match &e.kind {
            ExprKind::Lit(l) => match l {
                Lit::Unit => SVal::Unit,
                Lit::Bool(b) => SVal::Bool(b.to_string()),
                Lit::Int(v) => SVal::Int(lit(*v)),
                Lit::F64(v) if v.trunc() == *v && v.abs() <= EXACT as f64 && !(*v == 0.0 && v.is_sign_negative()) => num_lit(*v as i128),
                Lit::F64(v) => SVal::F64(fp::lit(*v)),
            },
            ExprKind::Var(v) => fr.env[*v as usize].clone().unwrap_or_else(|| self.default(&e.ty)),
            ExprKind::Old(v) => fr.entry[*v as usize].clone().unwrap_or_else(|| self.default(&e.ty)),
            ExprKind::Result => fr.result.clone().unwrap_or(SVal::Unit),
            ExprKind::Unary(op, a) => {
                let x = self.expr_m(fr, a, reach, math);
                match (op, &e.ty) {
                    (UnOp::Not, _) => SVal::Bool(not(&x.bool())),
                    (UnOp::Neg, Ty::Int(t)) => {
                        let r = format!("(- {})", x.int());
                        if !math {
                            self.ob(fr, ObKind::Overflow("-"), sp, reach, in_range(*t, &r));
                        }
                        SVal::Int(r)
                    }
                    (UnOp::BitNot, Ty::Int(t)) => {
                        let b = self.bv_of(*t, &x.int());
                        self.int_of_bv(*t, &format!("(bvnot {b})"))
                    }
                    (UnOp::Neg, Ty::F64) => match x {
                        // `-0` is not an integer here: only when 0 is excluded.
                        SVal::Num { nan, int, lo, hi } if lo > 0 || hi < 0 => SVal::Num { nan, int: format!("(- {int})"), lo: -hi, hi: -lo },
                        x => SVal::F64(fp::neg(&x.f64())),
                    },
                    _ => {
                        self.unsupported(format!("`{op:?}` on {}", e.ty));
                        self.default(&e.ty)
                    }
                }
            }
            ExprKind::Binary(op, a, b) => self.binary(fr, *op, a, b, &e.ty, sp, reach, math),
            ExprKind::Cond(c, a, b) => {
                let c = self.expr_m(fr, c, reach, math).bool();
                // Each branch may write locals (in-out calls, lets): run them
                // from the same state and merge. Likewise, each branch's
                // calls returned only if that branch ran.
                let before = fr.env.clone();
                let ret0 = self.returned.clone();
                let x = self.expr_m(fr, a, &and(reach, &c), math);
                let after_a = std::mem::replace(&mut fr.env, before);
                let ret_a = std::mem::replace(&mut self.returned, ret0);
                let y = self.expr_m(fr, b, &and(reach, &not(&c)), math);
                let after_b = std::mem::take(&mut fr.env);
                let ret_b = self.returned.clone();
                fr.env = merge_env(&c, &after_a, &after_b);
                self.join_returned(&c, ret_a, ret_b);
                ite(&c, &x, &y)
            }
            ExprKind::Let(v, init, body) => {
                let x = self.expr_m(fr, init, reach, math);
                fr.env[*v as usize] = Some(x);
                self.expr_m(fr, body, reach, math)
            }
            ExprKind::Call(fid, args) => {
                let vals: Vec<SVal> = args.iter().map(|a| self.expr_m(fr, a, reach, math)).collect();
                let (r, finals) = self.call(fr, *fid, vals, sp, reach);
                if self.mem {
                    // What memory holds after the call follows the parameters.
                    self.set_memory(fr, finals.get(args.len()).cloned());
                }
                // Write back in-out arguments.
                let callee = &self.m.functions[*fid as usize];
                for (i, a) in args.iter().enumerate() {
                    if callee.mode(i) == ParamMode::InOut {
                        if let Some((v, path)) = zoni_core::check::place_of(a) {
                            let cur = fr.env[v as usize].clone().unwrap_or(SVal::Unit);
                            fr.env[v as usize] = Some(set_path(cur, &path, finals[i].clone()));
                        }
                    }
                }
                r
            }
            ExprKind::Len(a) => match self.expr_m(fr, a, reach, math) {
                SVal::Slice { len, .. } => SVal::Int(len),
                _ => {
                    shape_error();
                    SVal::Int("0".into())
                }
            },
            ExprKind::Intrinsic(Intrinsic::SliceToVec, args) if matches!(&args[0].ty, Ty::Slice(t) if self.in_memory(t)) => {
                let s = self.expr_m(fr, &args[0], reach, math);
                self.copy(fr, &s)
            }
            ExprKind::Index(a, i) | ExprKind::Get(a, i) => {
                let s = self.expr_m(fr, a, reach, math);
                let i = self.expr_m(fr, i, reach, math).int();
                let SVal::Slice { arr, off, len } = s else {
                    shape_error();
                    return self.default(&e.ty);
                };
                let ok = format!("(and (<= 0 {i}) (< {i} {len}))");
                let elem_ty = match &e.ty {
                    Ty::Option(t) => (**t).clone(),
                    t => t.clone(),
                };
                let r = self.sym("Int", "elem");
                let x = self.read(fr, &arr, &format!("(+ {off} {i})"));
                self.assert(&format!("(= {r} {x})"));
                if let Ty::Int(it) = elem_ty {
                    self.assert(&in_range(it, &r));
                }
                if matches!(e.kind, ExprKind::Index(..)) {
                    { // also in contracts: well-definedness
                        self.ob(fr, ObKind::Bounds, sp, reach, ok);
                    }
                    SVal::Int(r)
                } else {
                    SVal::Opt(ok, Box::new(SVal::Int(r)))
                }
            }
            ExprKind::Cast(a) => {
                let x = self.expr_m(fr, a, reach, math);
                match (&a.ty, &e.ty) {
                    (Ty::Int(_), Ty::Int(t)) => {
                        { // also in contracts: well-definedness
                            self.ob(fr, ObKind::Cast, sp, reach, in_range(*t, &x.int()));
                        }
                        x
                    }
                    // Lengths are below 2^53, so exact.
                    (Ty::Int(_), Ty::F64) if matches!(a.kind, ExprKind::Len(_)) => SVal::Num { nan: "false".into(), int: x.int(), lo: 0, hi: MAX_SLICE },
                    (Ty::Int(it), Ty::F64) => self.int_to_num_at(fr, sp, reach, math, elem_read(a), "false", &x.int(), *it),
                    (Ty::F64, Ty::Int(t)) if matches!(x, SVal::Num { .. }) => {
                        let SVal::Num { nan, int, .. } = x else { unreachable!() };
                        self.ob(fr, ObKind::Cast, sp, reach, and(&not(&nan), &in_range(*t, &int)));
                        SVal::Int(int)
                    }
                    (Ty::F64, Ty::Int(t)) => {
                        let v = self.define(fp::SORT, &x.f64(), "cast");
                        self.ob(fr, ObKind::Cast, sp, reach, fp::cast_ok(&v, t.min_value(), t.max_value()));
                        let r = self.define("Int", &fp::cast_value(&v, t.bits(), t.signed()), "cast");
                        SVal::Int(r)
                    }
                    (Ty::F64, Ty::F64) => x,
                    _ => {
                        self.unsupported(format!("conversion from {} to {}", a.ty, e.ty));
                        self.default(&e.ty)
                    }
                }
            }
            ExprKind::Some(a) => {
                let x = self.expr_m(fr, a, reach, math);
                SVal::Opt("true".into(), Box::new(x))
            }
            ExprKind::None => match &e.ty {
                Ty::Option(t) => SVal::Opt("false".into(), Box::new(self.default(t))),
                _ => SVal::Unit,
            },
            ExprKind::StructLit(_, fields) => SVal::Struct(fields.iter().map(|x| self.expr_m(fr, x, reach, math)).collect()),
            ExprKind::Field(a, idx) => match self.expr_m(fr, a, reach, math) {
                SVal::Struct(fs) => fs.get(*idx as usize).cloned().unwrap_or_else(|| {
                    shape_error();
                    SVal::Unit
                }),
                _ => {
                    shape_error();
                    self.default(&e.ty)
                }
            },
            ExprKind::Intrinsic(i, args) => self.intrinsic(fr, *i, args, &e.ty, sp, reach, math),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn binary(&mut self, fr: &mut Frame, op: BinOp, a: &Expr, b: &Expr, ty: &Ty, sp: Span, reach: &str, math: bool) -> SVal {
        if op.is_logic() {
            let x = self.expr_m(fr, a, reach, math).bool();
            let guard = if op == BinOp::And { and(reach, &x) } else { and(reach, &not(&x)) };
            // The right side runs only sometimes: merge its writes, and its
            // calls returned only when it ran.
            let before = fr.env.clone();
            let ret0 = self.returned.clone();
            let y = self.expr_m(fr, b, &guard, math).bool();
            let after = std::mem::take(&mut fr.env);
            let ret_b = std::mem::replace(&mut self.returned, ret0.clone());
            fr.env = if op == BinOp::And { merge_env(&x, &after, &before) } else { merge_env(&x, &before, &after) };
            if op == BinOp::And {
                self.join_returned(&x, ret_b, ret0);
            } else {
                self.join_returned(&x, ret0, ret_b);
            }
            return SVal::Bool(if op == BinOp::And { and(&x, &y) } else { or(&x, &y) });
        }
        // `1 / x > 0` (the guarded entries' test that `x` is not -0): true
        // exactly when `x` is positive and finite, or +0. Stated without
        // the division, which Z3 handles slowly. (A positive finite `x`
        // gives at least 1 / f64::MAX, about 5.6e-309, so never 0.)
        if op == BinOp::Gt && is_f64_lit(b, |v| v == 0.0) {
            if let ExprKind::Binary(BinOp::Div, one, x) = &a.kind {
                if is_f64_lit(one, |v| v == 1.0) && x.ty == Ty::F64 {
                    let x = self.expr_m(fr, x, reach, math).f64();
                    return SVal::Bool(fp::recip_positive(&x));
                }
            }
        }
        let xv = self.expr_m(fr, a, reach, math);
        let yv = self.expr_m(fr, b, reach, math);
        if a.ty == Ty::F64 {
            if let Some((r, exact)) = num_binary(op, &xv, &yv).filter(|(_, exact)| !(self.float_exact && exact.is_some())) {
                let r = self.name_val(r, "n");
                if let Some(c) = exact {
                    self.ob(fr, ObKind::Exact, sp, reach, c);
                }
                return r;
            }
            let (x, y) = (xv.f64(), yv.f64());
            let sym = op.symbol();
            if op.is_comparison() {
                return SVal::Bool(fp::cmp(sym, &x, &y));
            }
            if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem) {
                self.unsupported(format!("`{sym}` on f64"));
                return self.default(ty);
            }
            if self.doubles {
                return SVal::F64(self.sym(fp::SORT, "f"));
            }
            let r = fp::arith(sym, &x, &y);
            return SVal::F64(self.define(fp::SORT, &r, "f"));
        }
        if op.is_comparison() {
            let r = match (&xv, &yv) {
                (SVal::Bool(x), SVal::Bool(y)) => match op {
                    BinOp::Eq => format!("(= {x} {y})"),
                    _ => format!("(not (= {x} {y}))"),
                },
                _ => {
                    let (x, y) = (xv.int(), yv.int());
                    match op {
                        BinOp::Eq => format!("(= {x} {y})"),
                        BinOp::Ne => format!("(not (= {x} {y}))"),
                        BinOp::Lt => format!("(< {x} {y})"),
                        BinOp::Le => format!("(<= {x} {y})"),
                        BinOp::Gt => format!("(> {x} {y})"),
                        _ => format!("(>= {x} {y})"),
                    }
                }
            };
            return SVal::Bool(r);
        }
        let Ty::Int(t) = *ty else {
            self.unsupported(format!("`{}` on {ty}", op.symbol()));
            return SVal::Int("0".into());
        };
        let (x, y) = (xv.int(), yv.int());
        let r = match op {
            BinOp::Add => format!("(+ {x} {y})"),
            BinOp::Sub => format!("(- {x} {y})"),
            BinOp::Mul => format!("(* {x} {y})"),
            BinOp::Div | BinOp::Rem => {
                { // also in contracts: well-definedness
                    self.ob(fr, ObKind::DivZero, sp, reach, format!("(not (= {y} 0))"));
                }
                if op == BinOp::Rem && t.signed() && !math {
                    // `MIN % -1` traps like `MIN / -1`, although its value (0) fits.
                    self.ob(fr, ObKind::Overflow("%"), sp, reach, format!("(not (and (= {x} {}) (= {y} (- 1))))", lit(t.min_value())));
                }
                let q = tdiv(&x, &y);
                if op == BinOp::Div { q } else { format!("(- {x} (* {y} {q}))") }
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                let f = match op {
                    BinOp::BitAnd => "bvand",
                    BinOp::BitOr => "bvor",
                    _ => "bvxor",
                };
                let (bx, by) = (self.bv_of(t, &x), self.bv_of(t, &y));
                return self.int_of_bv(t, &format!("({f} {bx} {by})"));
            }
            BinOp::Shl | BinOp::Shr => {
                { // also in contracts: well-definedness
                    self.ob(fr, ObKind::Shift, sp, reach, format!("(and (<= 0 {y}) (< {y} {}))", t.bits()));
                }
                // In a clause, and in a callee inlined from one, `x` can be
                // out of its type's range (clause arithmetic is
                // mathematical), and the interpreter shifts it right by
                // floor division. The bit-vector form wraps `x` first, so it
                // is used there only for left shifts, whose low bits depend
                // only on the low bits of `x`.
                if let Some(k) = z3::parse_int(&y).filter(|k| (0..t.bits() as i128).contains(k)) {
                    if !((math || self.contract_depth > 0) && op == BinOp::Shr) {
                        return self.shift_bv(t, op == BinOp::Shl, &x, k);
                    }
                }
                let p = pow2(&y, t.bits());
                return SVal::Int(if op == BinOp::Shl { wrap(t, &format!("(* {x} {p})")) } else { format!("(div {x} {p})") });
            }
            _ => unreachable!(),
        };
        if !math {
            let sym = op.symbol();
            self.ob(fr, ObKind::Overflow(sym), sp, reach, in_range(t, &r));
        }
        let r = self.define("Int", &r, "t");
        SVal::Int(r)
    }

    #[allow(clippy::too_many_arguments)]
    fn intrinsic(&mut self, fr: &mut Frame, i: Intrinsic, args: &[Expr], ty: &Ty, sp: Span, reach: &str, math: bool) -> SVal {
        use Intrinsic::*;
        let vals: Vec<SVal> = args.iter().map(|a| self.expr_m(fr, a, reach, math)).collect();
        let it = ty.as_int();
        match i {
            WrappingAdd | WrappingSub | WrappingMul => {
                let f = match i {
                    WrappingAdd => "+",
                    WrappingSub => "-",
                    _ => "*",
                };
                SVal::Int(wrap(it.unwrap(), &format!("({f} {} {})", vals[0].int(), vals[1].int())))
            }
            WrappingShl | WrappingShr => {
                let t = it.unwrap();
                // As for `>>`: no bit-vector right shift of a value that may
                // be out of range.
                if let Some(k) = z3::parse_int(&vals[1].int()).filter(|_| !((math || self.contract_depth > 0) && i == WrappingShr)) {
                    return self.shift_bv(t, i == WrappingShl, &vals[0].int(), k.rem_euclid(t.bits() as i128));
                }
                let amt = format!("(mod {} {})", vals[1].int(), t.bits());
                let p = pow2(&amt, t.bits());
                SVal::Int(if i == WrappingShl { wrap(t, &format!("(* {} {p})", vals[0].int())) } else { format!("(div {} {p})", vals[0].int()) })
            }
            SaturatingAdd | SaturatingSub => {
                let t = it.unwrap();
                let f = if i == SaturatingAdd { "+" } else { "-" };
                let r = format!("({f} {} {})", vals[0].int(), vals[1].int());
                let (lo, hi) = (lit(t.min_value()), lit(t.max_value()));
                SVal::Int(format!("(ite (< {r} {lo}) {lo} (ite (> {r} {hi}) {hi} {r}))"))
            }
            IsSome => match &vals[0] {
                SVal::Opt(s, _) => SVal::Bool(s.clone()),
                _ => {
                    shape_error();
                    SVal::Bool("false".into())
                }
            },
            Unwrap => match &vals[0] {
                SVal::Opt(s, v) => {
                    { // also in contracts: well-definedness
                        self.ob(fr, ObKind::Unwrap, sp, reach, s.clone());
                    }
                    (**v).clone()
                }
                _ => {
                    shape_error();
                    self.default(ty)
                }
            },
            UnwrapOr => match &vals[0] {
                SVal::Opt(s, v) => ite(s, v, &vals[1]),
                _ => vals[1].clone(),
            },
            SliceToVec | VecAsSlice => vals[0].clone(),
            SubSlice => {
                let SVal::Slice { arr, off, len } = &vals[0] else {
                    shape_error();
                    return self.default(ty);
                };
                let (lo, hi) = (vals[1].int(), vals[2].int());
                { // also in contracts: well-definedness
                    self.ob(fr, ObKind::SubSlice, sp, reach, format!("(and (<= 0 {lo}) (<= {lo} {hi}) (<= {hi} {len}))"));
                }
                SVal::Slice { arr: arr.clone(), off: format!("(+ {off} {lo})"), len: format!("(- {hi} {lo})") }
            }
            AsciiLower => {
                let x = vals[0].int();
                SVal::Int(format!("(ite (and (<= 65 {x}) (<= {x} 90)) (+ {x} 32) {x})"))
            }
            JsIndex => {
                let SVal::Slice { arr, off, len } = &vals[0] else {
                    shape_error();
                    return self.default(ty);
                };
                let (ok, k) = self.js_index(&vals[1], len);
                let ok = self.define("Bool", &ok, "inb");
                let r = self.sym("Int", "elem");
                let x = self.read(fr, arr, &format!("(+ {off} {k})"));
                self.assert(&format!("(= {r} {x})"));
                if let Ty::Option(t) = ty {
                    if let Ty::Int(it) = **t {
                        self.assert(&in_range(it, &r));
                    }
                }
                SVal::Opt(ok, Box::new(SVal::Int(r)))
            }
            JsToNumber => match &vals[0] {
                SVal::Opt(s, v) => match args[0].ty.clone() {
                    Ty::Option(t) if matches!(*t, Ty::Int(_)) => self.int_to_num_at(fr, sp, reach, math, elem_read(&args[0]), &not(s), &v.int(), t.as_int().unwrap()),
                    _ => SVal::F64(format!("(ite {s} {} {})", fp::from_int(&v.int()), fp::nan())),
                },
                _ => {
                    shape_error();
                    SVal::F64(fp::nan())
                }
            },
            JsToUint8 => match &vals[0] {
                SVal::Int(x) => SVal::Int(format!("(mod {x} 256)")),
                SVal::Num { nan, int, .. } if nan == "false" => SVal::Int(format!("(mod {int} 256)")),
                SVal::Num { nan, int, .. } => SVal::Int(format!("(ite {nan} 0 (mod {int} 256))")),
                v => {
                    let x = self.define(fp::SORT, &v.f64(), "num");
                    SVal::Int(format!("(mod {} 256)", fp::to_uint32(&x)))
                }
            },
            JsToInt32 | JsToUint32 if matches!(vals[0], SVal::Num { .. }) => {
                let SVal::Num { nan, int, lo, hi } = &vals[0] else { unreachable!() };
                let (lo, hi) = (*lo, *hi);
                let r = if let Some(v) = z3::parse_int(int) {
                    let u = v.rem_euclid(1 << 32);
                    lit(if i == JsToInt32 && u >= 1 << 31 { u - (1 << 32) } else { u })
                } else if (i == JsToInt32 && lo >= -(1 << 31) && hi < 1 << 31) || (i == JsToUint32 && lo >= 0 && hi < 1 << 32) {
                    // Already in range: the conversion is the identity.
                    int.clone()
                } else {
                    let u = format!("(mod {int} 4294967296)");
                    if i == JsToInt32 { format!("(let ((u {u})) (ite (>= u 2147483648) (- u 4294967296) u))") } else { u }
                };
                if nan == "false" {
                    return SVal::Int(r);
                }
                SVal::Int(self.define("Int", &format!("(ite {nan} 0 {r})"), "int32"))
            }
            JsToInt32 | JsToUint32 => {
                let x = self.define(fp::SORT, &vals[0].f64(), "num");
                let to = if i == JsToInt32 { IntTy::I32 } else { IntTy::U32 };
                if self.doubles {
                    let n = self.sym("Int", "i");
                    self.assert(&in_range(to, &n));
                    return SVal::Int(n);
                }
                let r = if i == JsToInt32 { fp::to_int32(&x) } else { fp::to_uint32(&x) };
                SVal::Int(self.define("Int", &r, "int32"))
            }
            JsSubarray => {
                let SVal::Slice { arr, off, len } = &vals[0] else {
                    shape_error();
                    return self.default(ty);
                };
                let len = self.define("Int", len, "len");
                let clamp = |v: &SVal| match v {
                    SVal::Num { nan, int, .. } => {
                        format!("(ite {nan} 0 (ite (< {int} 0) (ite (< (+ {len} {int}) 0) 0 (+ {len} {int})) (ite (> {int} {len}) {len} {int})))")
                    }
                    v => fp::clamp_relative(&v.f64(), &len),
                };
                let lo = self.define("Int", &clamp(&vals[1]), "lo");
                let hi = self.define("Int", &clamp(&vals[2]), "hi");
                let hi = format!("(ite (< {hi} {lo}) {lo} {hi})");
                SVal::Slice { arr: arr.clone(), off: format!("(+ {off} {lo})"), len: format!("(- {hi} {lo})") }
            }
            F64Floor | F64Trunc if matches!(vals[0], SVal::Num { .. }) => vals[0].clone(),
            F64Abs => match &vals[0] {
                SVal::Num { nan, int, lo, hi } => {
                    let (lo2, hi2) = if *lo >= 0 { (*lo, *hi) } else if *hi <= 0 { (-hi, -lo) } else { (0, (-lo).max(*hi)) };
                    SVal::Num { nan: nan.clone(), int: format!("(ite (< {int} 0) (- {int}) {int})"), lo: lo2, hi: hi2 }
                }
                v => SVal::F64(fp::abs(&v.f64())),
            },
            F64Floor => SVal::F64(fp::floor(&vals[0].f64())),
            F64Trunc => SVal::F64(fp::trunc(&vals[0].f64())),
            F64Min | F64Max if matches!((&vals[0], &vals[1]), (SVal::Num { .. }, SVal::Num { .. })) => {
                let (SVal::Num { nan: n1, int: x, lo: l1, hi: h1 }, SVal::Num { nan: n2, int: y, lo: l2, hi: h2 }) = (&vals[0], &vals[1]) else { unreachable!() };
                let max = i == F64Max;
                let pick = if max { format!("(ite (> {x} {y}) {x} {y})") } else { format!("(ite (< {x} {y}) {x} {y})") };
                let (lo, hi) = if max { (*l1.max(l2), *h1.max(h2)) } else { (*l1.min(l2), *h1.min(h2)) };
                SVal::Num { nan: or(n1, n2), int: pick, lo, hi }
            }
            F64Min | F64Max => {
                let (x, y) = (self.define(fp::SORT, &vals[0].f64(), "a"), self.define(fp::SORT, &vals[1].f64(), "b"));
                SVal::F64(fp::min_max(i == F64Max, &x, &y))
            }
        }
    }

    /// A call inside a contract clause: the callee's exact meaning when it is
    /// loop-free (inlined, with its `requires` as obligations), otherwise an
    /// unconstrained value. Its `ensures` is never assumed (see
    /// `contract_depth`).
    #[allow(clippy::too_many_arguments)]
    fn contract_call(&mut self, fr: &Frame, fid: FnId, args: Vec<SVal>, genv: Env, sp: Span, reach: &str, recursive: bool) -> (SVal, Vec<SVal>) {
        let g = &self.m.functions[fid as usize];
        let opaque = !self.loop_free[fid as usize] || recursive || self.stack.len() as u32 > self.inline_depth;
        // A recursive callee's preconditions are not evaluated again (a
        // clause that calls its own function would never stop unfolding);
        // the call is opaque, so its obligation stays unproved.
        if !(recursive || self.stack.len() as u32 > self.inline_depth) {
            let mut gf = Frame { f: g, env: genv.clone(), entry: genv.clone(), result: None, via: fr.via.clone(), ret_ty: g.ret.clone() };
            let mut pre = reach.to_string();
            self.stack.push(fid);
            for (k, r) in g.contract.requires.iter().enumerate() {
                let t = self.contract_expr(&mut gf, r, &pre.clone(), true).bool();
                self.ob(fr, ObKind::CalleeRequires(g.name.clone(), k), sp, &pre.clone(), t.clone());
                pre = and(&pre, &t);
            }
            self.stack.pop();
        }
        if opaque {
            self.ob(fr, ObKind::Opaque(g.name.clone()), sp, reach, "false".into());
            let result = self.fresh_with(&g.ret, &format!("{}.opaque", g.name), false);
            let mut finals = args.clone();
            finals.extend(self.memory(fr));
            for (i, &p) in g.params.iter().enumerate() {
                if g.mode(i) == ParamMode::InOut {
                    finals[i] = self.fresh_with(&g.locals[p as usize].ty.clone(), &g.locals[p as usize].name, false);
                }
            }
            return (result, finals);
        }
        // The body runs with machine semantics, as the interpreter runs it;
        // calls inside it stay contract calls (`contract_depth` is kept).
        // Its return condition is not used: the clause is never executed
        // (`contract_depth`), so nothing follows from the call returning.
        let (r, finals, _) = self.inline(fr, fid, args, genv, reach);
        (r, finals)
    }

    /// A call: modular when the callee has a contract, inlined otherwise.
    ///
    /// The call is reached only if the calls before it in the statement
    /// returned, so it runs under `reach` and `returned`, with `returned`
    /// reset while the callee's own code is followed. Afterwards `returned`
    /// is what it was, and, outside clauses, also that this callee returned
    /// (`call_at`).
    fn call(&mut self, fr: &Frame, fid: FnId, args: Vec<SVal>, sp: Span, reach: &str) -> (SVal, Vec<SVal>) {
        let before = std::mem::replace(&mut self.returned, "true".into());
        let reach = and(reach, &before);
        let (r, finals, ret) = self.call_at(fr, fid, args, sp, &reach);
        self.returned = match ret {
            Some(ret) => {
                let t = and(&before, &ret);
                self.define("Bool", &t, "returned")
            }
            None => before,
        };
        (r, finals)
    }

    /// `call` under the reach at the call. The third result is the
    /// condition under which the call returned: for a call whose body was
    /// inlined outside a clause, the disjunction of its return points'
    /// reach; for a modular call to a callee with an `ensures`, a fresh
    /// condition, the only one under which that `ensures` is assumed.
    /// `None` otherwise: nothing is learned from a clause call, or from a
    /// modular call without an `ensures`.
    fn call_at(&mut self, fr: &Frame, fid: FnId, args: Vec<SVal>, sp: Span, reach: &str) -> (SVal, Vec<SVal>, Option<String>) {
        let g = &self.m.functions[fid as usize];
        // A callee without `ensures` (only a `requires`, such as the
        // parameter ranges number lowering states, `Contract::specialized`)
        // is inlined like one without a contract, and its `requires` are
        // obligations at the call. A modular call would add nothing (there
        // is no `ensures` to assume), but lose what inlining knows about
        // the result.
        let has_contract = !g.contract.ensures.is_empty();
        let mut genv: Env = vec![None; g.locals.len()];
        for (i, &p) in g.params.iter().enumerate() {
            genv[p as usize] = args.get(i).cloned();
        }
        if self.mem {
            genv.push(self.memory(fr));
        }
        let recursive = self.stack.contains(&fid);
        if self.contract_depth > 0 {
            let (r, finals) = self.contract_call(fr, fid, args, genv, sp, reach, recursive);
            return (r, finals, None);
        }
        // Within a recursive cycle, every call must make the measure smaller.
        let me = self.m.functions.iter().position(|h| std::ptr::eq(h, fr.f));
        if let Some(me) = me {
            if self.sccs[me] == self.sccs[fid as usize] && !g.contract.decreases.is_empty() && !fr.f.contract.decreases.is_empty() {
                let mut at_entry = Frame { f: fr.f, env: fr.entry.clone(), entry: fr.entry.clone(), result: None, via: fr.via.clone(), ret_ty: fr.ret_ty.clone() };
                let before = self.measure(&mut at_entry, &fr.f.contract.decreases, reach);
                let mut gm = Frame { f: g, env: genv.clone(), entry: genv.clone(), result: None, via: fr.via.clone(), ret_ty: g.ret.clone() };
                let after = self.measure(&mut gm, &g.contract.decreases, reach);
                self.ob(fr, ObKind::MeasureInteger, sp, reach, measure_integer(&before, &after));
                self.ob(fr, ObKind::DecreasesCall(g.name.clone()), sp, reach, measure_lt(&before, &after));
            }
        }
        if has_contract || recursive || self.stack.len() as u32 > self.inline_depth {
            if has_contract {
                self.assumed.insert(g.name.clone());
            }
            let mut gf = Frame { f: g, env: genv.clone(), entry: genv.clone(), result: None, via: fr.via.clone(), ret_ty: g.ret.clone() };
            // The callee's postcondition is only promised when its
            // precondition holds.
            let mut pre = reach.to_string();
            for (k, r) in g.contract.requires.iter().enumerate() {
                let t = self.contract_expr(&mut gf, r, &pre.clone(), true).bool();
                self.ob(fr, ObKind::CalleeRequires(g.name.clone(), k), sp, &pre.clone(), t.clone());
                pre = and(&pre, &t);
            }
            let pre = self.define("Bool", &pre, "pre");
            let result = self.fresh(&g.ret, &format!("{}.result", g.name));
            let mut finals = args.clone();
            for (i, &p) in g.params.iter().enumerate() {
                if g.mode(i) == ParamMode::InOut {
                    let t = g.locals[p as usize].ty.clone();
                    finals[i] = self.fresh(&t, &g.locals[p as usize].name);
                    gf.env[p as usize] = Some(finals[i].clone());
                }
            }
            if self.mem {
                // The callee's `ensures` speaks of memory when it returns.
                if self.touches[fid as usize] {
                    let m = self.fresh_memory();
                    self.set_memory(&mut gf, Some(m));
                }
                finals.extend(self.memory(&gf));
            }
            gf.result = Some(result.clone());
            // The `ensures` holds only where the call returned. That is a
            // fresh condition `r`, true only on paths that continue after
            // the call (`returned`). Asserting `pre => ensures` instead made
            // a vacuous `ensures` (`false`, for a callee that never returns)
            // a global fact, `not pre`, which also "proved" every obligation
            // before the call under the same reach (journal E34, review).
            let ret = (!g.contract.ensures.is_empty()).then(|| self.sym("Bool", &format!("{}.returned", g.name)));
            let cond = match &ret {
                Some(r) => and(&pre, r),
                None => pre.clone(),
            };
            let saved = std::mem::replace(&mut self.float_exact, true);
            for e in &g.contract.ensures {
                let t = self.contract_expr(&mut gf, e, &pre, false).bool();
                self.assert(&format!("(=> {cond} {t})"));
            }
            self.float_exact = saved;
            return (result, finals, ret);
        }
        if !g.contract.requires.is_empty() {
            // Checked here, not assumed: the inlined body is reasoned about
            // with the actual arguments, so it needs no assumption about them.
            let mut gf = Frame { f: g, env: genv.clone(), entry: genv.clone(), result: None, via: fr.via.clone(), ret_ty: g.ret.clone() };
            let mut pre = reach.to_string();
            for (k, r) in g.contract.requires.iter().enumerate() {
                let t = self.contract_expr(&mut gf, r, &pre.clone(), true).bool();
                self.ob(fr, ObKind::CalleeRequires(g.name.clone(), k), sp, &pre.clone(), t.clone());
                pre = and(&pre, &t);
            }
        }
        let (r, finals, ret) = self.inline(fr, fid, args, genv, reach);
        (r, finals, Some(ret))
    }

    /// Symbolic execution of the callee's body at the call. Also returns
    /// the condition under which the body returned: the disjunction of its
    /// return points' reach (each of which implies `reach`). A path that
    /// loops forever or traps reaches no return point, except as the
    /// encoding over-approximates it: traps are obligations and do not cut
    /// the path, and a loop's exit is its head (invariants assumed, the
    /// variables it writes havocked) with the condition false.
    fn inline(&mut self, fr: &Frame, fid: FnId, args: Vec<SVal>, genv: Env, reach: &str) -> (SVal, Vec<SVal>, String) {
        let g = &self.m.functions[fid as usize];
        self.stack.push(fid);
        let mut gf = Frame { f: g, env: genv.clone(), entry: genv, result: None, via: Some(fr.via.clone().unwrap_or_else(|| g.name.clone())), ret_ty: g.ret.clone() };
        let flows = self.block(&mut gf, &g.body, reach.to_string());
        self.stack.pop();
        let mut rets = flows.ret;
        // Core rejects a non-unit function that can finish without
        // returning (ZC0002), so a normal exit of one is a path the encoding
        // could not rule out (`while true` behind a guard), not a result.
        // It still counts as returning, with a value nothing is known about:
        // the return condition must not depend on the Core check.
        if let Some(n) = flows.normal {
            if g.ret == Ty::Unit {
                rets.push((n, SVal::Unit));
            } else if n.reach != "false" {
                let v = self.fresh_with(&g.ret, &format!("{}.noreturn", g.name), self.contract_depth == 0);
                rets.push((n, v));
            }
        }
        if rets.is_empty() {
            let mut finals = args;
            finals.extend(self.memory(fr));
            return (self.default(&g.ret), finals, "false".into());
        }
        let cond = or_all(rets.iter().map(|(st, _)| st.reach.clone()).collect());
        // Always a symbol of its own, also for one return point whose reach
        // is already named: only this use of it may be left undefined.
        let returned = if cond == "true" || cond == "false" {
            cond
        } else {
            let r = self.sym("Bool", &format!("{}.returned", g.name));
            self.assert(&format!("(= {r} {cond})"));
            self.return_conds.insert(r.clone());
            r
        };
        // Merge the returns into one result and one set of finals.
        let mut result = rets[0].1.clone();
        // The parameters' final values, then (if modelled) memory's.
        let mut outs: Vec<usize> = g.params.iter().map(|&p| p as usize).collect();
        if self.mem {
            outs.push(g.locals.len());
        }
        let mut finals: Vec<SVal> = outs.iter().map(|&p| rets[0].0.env[p].clone().unwrap_or(SVal::Unit)).collect();
        for (st, v) in rets.iter().skip(1) {
            let c = self.define("Bool", &st.reach, "ret");
            result = ite(&c, v, &result);
            for (i, &p) in outs.iter().enumerate() {
                let x = st.env[p].clone().unwrap_or(SVal::Unit);
                finals[i] = ite(&c, &x, &finals[i]);
            }
        }
        let _ = &gf.ret_ty;
        let result = self.name_val(result, &format!("{}.result", g.name));
        let finals = finals.into_iter().map(|v| self.name_val(v, "final")).collect();
        (result, finals, returned)
    }
}

thread_local! {
    /// Set when the encoding meets a value of an unexpected shape (an
    /// integer where a slice was expected, say). The encoding would then have
    /// to guess, so the proof is reported unsupported instead.
    static SHAPE_ERROR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn shape_error() {
    SHAPE_ERROR.with(|s| s.set(true));
}

/// Integers up to 2^53 are exactly representable as `f64`.
const EXACT: i128 = 1 << 53;

fn num_lit(v: i128) -> SVal {
    SVal::Num { nan: "false".into(), int: lit(v), lo: v, hi: v }
}

/// An integer of type `t` as an `f64` (NaN when `nan`).
fn int_to_num(nan: &str, x: &str, t: IntTy) -> SVal {
    let (lo, hi) = (t.min_value(), t.max_value());
    if lo >= -EXACT && hi <= EXACT {
        SVal::Num { nan: nan.into(), int: x.into(), lo, hi }
    } else {
        let v = fp::from_int(x);
        SVal::F64(if nan == "false" { v } else { format!("(ite {nan} {} {v})", fp::nan()) })
    }
}

/// `f64` arithmetic and comparisons on exact integers, when the result is
/// still an exact integer that is not `-0`. `None` means: use `Float64`.
fn num_binary(op: BinOp, a: &SVal, b: &SVal) -> Option<(SVal, Option<String>)> {
    let (SVal::Num { nan: na, int: x, lo: l1, hi: h1 }, SVal::Num { nan: nb, int: y, lo: l2, hi: h2 }) = (a, b) else { return None };
    let (l1, h1, l2, h2) = (*l1, *h1, *l2, *h2);
    let nan = or(na, nb);
    let ok = not(&nan);
    let cmp = |o: &str| SVal::Bool(and(&ok, &format!("({o} {x} {y})")));
    let (int, lo, hi) = match op {
        BinOp::Eq => return Some((cmp("="), None)),
        BinOp::Ne => return Some((SVal::Bool(or(&nan, &format!("(not (= {x} {y}))"))), None)),
        BinOp::Lt => return Some((cmp("<"), None)),
        BinOp::Le => return Some((cmp("<="), None)),
        BinOp::Gt => return Some((cmp(">"), None)),
        BinOp::Ge => return Some((cmp(">="), None)),
        // Neither side is -0, so neither is the sum or difference.
        BinOp::Add => (format!("(+ {x} {y})"), l1 + l2, h1 + h2),
        BinOp::Sub => (format!("(- {x} {y})"), l1 - h2, h1 - l2),
        // A zero product is -0 when exactly one side is negative. Neither
        // side is -0, so a strictly positive side makes a zero product +0.
        BinOp::Mul if l1 > 0 || l2 > 0 || (l1 >= 0 && l2 >= 0) || ((l1 > 0 || h1 < 0) && (l2 > 0 || h2 < 0)) => {
            let ps = [l1 * l2, l1 * h2, h1 * l2, h1 * h2];
            (format!("(* {x} {y})"), *ps.iter().min().unwrap(), *ps.iter().max().unwrap())
        }
        // fmod of a non-negative dividend by a non-zero divisor.
        BinOp::Rem if l1 >= 0 && (l2 > 0 || h2 < 0) => {
            let m = l2.abs().max(h2.abs());
            (format!("(mod {x} {y})"), 0, h1.min(m - 1))
        }
        _ => return None,
    };
    if lo >= -EXACT && hi <= EXACT {
        return Some((SVal::Num { nan, int, lo, hi }, None));
    }
    // Sums, differences and products (counters, accumulators, scaled
    // bounds) stay integers if they stay within 2^53: an obligation, not an
    // assumption. (A product only gets here when it cannot be -0.)
    if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
        let ok = or(&nan, &format!("(and (<= (- {EXACT}) {int}) (<= {int} {EXACT}))"));
        return Some((SVal::Num { nan, int, lo: lo.clamp(-EXACT, EXACT), hi: hi.clamp(-EXACT, EXACT) }, Some(ok)));
    }
    None
}

fn int_leaves(v: &SVal, out: &mut Vec<String>) {
    match v {
        SVal::Int(x) => out.push(x.clone()),
        SVal::Struct(fs) => fs.iter().for_each(|f| int_leaves(f, out)),
        SVal::Opt(_, x) => int_leaves(x, out),
        SVal::Slice { len, .. } => out.push(len.clone()),
        _ => {}
    }
}

/// `ite(c, a, b)` for every local.
fn merge_env(c: &str, a: &Env, b: &Env) -> Env {
    a.iter()
        .zip(b)
        .map(|(x, y)| match (x, y) {
            (Some(x), Some(y)) => Some(ite(c, x, y)),
            (x, None) => x.clone(),
            (None, y) => y.clone(),
        })
        .collect()
}

fn set_path(cur: SVal, path: &[u32], v: SVal) -> SVal {
    if path.is_empty() {
        return v;
    }
    match cur {
        SVal::Struct(mut fs) => {
            let i = path[0] as usize;
            let inner = std::mem::replace(&mut fs[i], SVal::Unit);
            fs[i] = set_path(inner, &path[1..], v);
            SVal::Struct(fs)
        }
        other => other,
    }
}

/// Locals a block may write, including through in-out arguments.
fn writes(b: &Block, m: &Module, out: &mut BTreeSet<VarId>) {
    for s in b {
        match &s.kind {
            StmtKind::Let { var, .. } | StmtKind::Assign { var, .. } | StmtKind::AssignField { var, .. } => {
                out.insert(*var);
            }
            StmtKind::If { then_, else_, .. } => {
                writes(then_, m, out);
                writes(else_, m, out);
            }
            StmtKind::While { body, step, .. } => {
                writes(body, m, out);
                writes(step, m, out);
            }
            _ => {}
        }
        walk_stmt_exprs(s, &mut |e| {
            if let ExprKind::Call(fid, args) = &e.kind {
                let g = &m.functions[*fid as usize];
                for (i, a) in args.iter().enumerate() {
                    if g.mode(i) == ParamMode::InOut {
                        if let Some((v, _)) = zoni_core::check::place_of(a) {
                            out.insert(v);
                        }
                    }
                }
            }
            if let ExprKind::Let(v, ..) = &e.kind {
                out.insert(*v);
            }
        });
    }
}

/// Locals an expression may write: in-out call arguments and let-bindings.
fn expr_writes(e: &Expr, m: &Module, out: &mut BTreeSet<VarId>) {
    walk_expr(e, &mut |x| {
        if let ExprKind::Call(fid, args) = &x.kind {
            let g = &m.functions[*fid as usize];
            for (i, a) in args.iter().enumerate() {
                if g.mode(i) == ParamMode::InOut {
                    if let Some((v, _)) = zoni_core::check::place_of(a) {
                        out.insert(v);
                    }
                }
            }
        }
        if let ExprKind::Let(v, ..) = &x.kind {
            out.insert(*v);
        }
    });
}

/// Truncating division (toward zero), as in the interpreter.
fn tdiv(x: &str, y: &str) -> String {
    format!("(ite (>= {x} 0) (ite (> {y} 0) (div {x} {y}) (- (div {x} (- {y})))) (ite (> {y} 0) (- (div (- {x}) {y})) (div (- {x}) (- {y}))))")
}

fn wrap(t: IntTy, x: &str) -> String {
    let m = 1i128 << t.bits();
    if t.signed() {
        let h = 1i128 << (t.bits() - 1);
        format!("(- (mod (+ {x} {h}) {m}) {h})")
    } else {
        format!("(mod {x} {m})")
    }
}

fn to_bv(t: IntTy, x: &str) -> String {
    format!("((_ int2bv {}) {x})", t.bits())
}

fn from_bv(t: IntTy, b: &str) -> String {
    if t.signed() {
        format!("(let ((b {b})) (ite (bvslt b (_ bv0 {n})) (- (bv2nat b) {m}) (bv2nat b)))", n = t.bits(), m = 1i128 << t.bits())
    } else {
        format!("(bv2nat {b})")
    }
}

/// `2^y` for `0 <= y < bits`, as a case split.
fn pow2(y: &str, bits: u32) -> String {
    let mut s = "1".to_string();
    for k in (1..bits).rev() {
        s = format!("(ite (= {y} {k}) {} {s})", 1i128 << k);
    }
    s
}

// ------------------------------------------------------------------ counterexamples

fn model_args(z: &mut z3::Z3, m: &Module, f: &Function, params: &[SVal], memory: &Option<SVal>) -> Option<Vec<zoni_interp::Value>> {
    use zoni_interp::{Buf, Value};
    let mut out = vec![];
    // Byte slices in memory: the argument, its first address and its length.
    let mut views: Vec<(usize, i128, i128)> = vec![];
    for (i, &p) in f.params.iter().enumerate() {
        let t = f.locals[p as usize].ty.clone();
        let v = match (&params[i], memory) {
            (SVal::Slice { arr, off, len }, Some(SVal::Slice { arr: bytes, .. })) if arr == MEM => {
                let at = z3::parse_int(z.values(std::slice::from_ref(off)).first()?)?;
                let n = z3::parse_int(z.values(std::slice::from_ref(len)).first()?)?;
                views.push((i, at, n));
                SVal::Slice { arr: bytes.clone(), off: off.clone(), len: len.clone() }
            }
            (v, _) => v.clone(),
        };
        out.push(model_value(z, m, &t, &v)?);
    }
    // Arguments the model lets overlap are views of one buffer.
    views.retain(|v| v.2 > 0);
    views.sort_by_key(|v| v.1);
    let mut k = 0;
    while k < views.len() {
        let lo = views[k].1;
        let mut hi = lo + views[k].2;
        let mut j = k + 1;
        while j < views.len() && views[j].1 < hi {
            hi = hi.max(views[j].1 + views[j].2);
            j += 1;
        }
        if j > k + 1 {
            let mut bytes = vec![Value::Int(0); (hi - lo) as usize];
            for &(i, at, n) in &views[k..j] {
                let own = out[i].elements();
                // A model that Z3 gave only in part is no counterexample.
                if own.len() as i128 != n {
                    return None;
                }
                bytes[(at - lo) as usize..(at - lo + n) as usize].clone_from_slice(&own);
            }
            let buf = Buf::new(bytes);
            for &(i, at, n) in &views[k..j] {
                out[i] = Value::Slice(buf.clone(), (at - lo) as usize, n as usize);
            }
        }
        k = j;
    }
    Some(out)
}

/// For an argument that views memory an earlier one also views, which one,
/// and where it starts relative to it.
fn shared_with(f: &Function, args: &[zoni_interp::Value], i: usize) -> String {
    use zoni_interp::Value::Slice;
    let Slice(b, s, n) = &args[i] else { return String::new() };
    for (j, a) in args[..i].iter().enumerate() {
        if let Slice(c, t, k) = a {
            if b.is(c) && *s < t + k && *t < s + n {
                return format!(" (the same memory as `{}`, from its byte {})", f.locals[f.params[j] as usize].name, *s as i128 - *t as i128);
            }
        }
    }
    String::new()
}

fn model_value(z: &mut z3::Z3, m: &Module, t: &Ty, v: &SVal) -> Option<zoni_interp::Value> {
    use zoni_interp::Value;
    Some(match (t, v) {
        (Ty::Unit, _) => Value::Unit,
        (Ty::Bool, SVal::Bool(b)) => Value::Bool(z.values(std::slice::from_ref(b)).first()? == "true"),
        (Ty::Int(_), SVal::Int(x)) => Value::Int(z3::parse_int(z.values(std::slice::from_ref(x)).first()?)?),
        (Ty::F64, SVal::Num { nan, int, .. }) => {
            let v = z.values(&[nan.clone(), int.clone()]);
            if v.first()? == "true" { Value::F64(f64::NAN) } else { Value::F64(z3::parse_int(v.get(1)?)? as f64) }
        }
        (Ty::F64, SVal::F64(x)) => {
            let v = z.values(&[format!("(fp.isNaN {x})"), format!("(fp.to_ieee_bv {x})")]);
            if v.first()? == "true" { Value::F64(f64::NAN) } else { Value::F64(fp::parse_bits(v.get(1)?)?) }
        }
        (Ty::Struct(id), SVal::Struct(fs)) => {
            let defs = m.structs[*id as usize].fields.clone();
            let mut vals = vec![];
            for ((_, ft), fv) in defs.iter().zip(fs) {
                vals.push(model_value(z, m, ft, fv)?);
            }
            Value::Struct(std::rc::Rc::new(vals))
        }
        (Ty::Option(inner), SVal::Opt(s, x)) => {
            if z.values(std::slice::from_ref(s)).first()? == "true" {
                Value::Opt(Some(Box::new(model_value(z, m, inner, x)?)))
            } else {
                Value::Opt(None)
            }
        }
        (Ty::Slice(elem) | Ty::Vec(elem), SVal::Slice { arr, off, len }) => {
            // Slices are encoded as arrays of integers; any other element
            // type has no model to replay.
            let Ty::Int(it) = **elem else { return None };
            let n = z3::parse_int(z.values(std::slice::from_ref(len)).first()?)?;
            if n > 4096 {
                return None;
            }
            let terms: Vec<String> = (0..n).map(|k| format!("(select {arr} (+ {off} {k}))")).collect();
            let vals = z.values(&terms);
            // Elements the solver left out of its model, or gave a value
            // outside the element type, are replayed as the nearest value
            // of that type (never as a byte unless the elements are bytes).
            let elems: Vec<Value> = vals.iter().map(|s| Value::Int(z3::parse_int(s).unwrap_or(0).clamp(it.min_value(), it.max_value()))).collect();
            let len = elems.len();
            Value::Slice(zoni_interp::Buf::new(elems), 0, len)
        }
        _ => return None,
    })
}

/// Run the function on the model with contract checks; describe the
/// failure if one occurs.
/// What happened when a counterexample was run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replay {
    /// The failure the interpreter reported.
    pub failure: String,
    /// Where it failed (traps) or the `return` that ran (postconditions).
    pub at: Option<Span>,
    /// The returned value, when the function returned.
    pub returned: Option<String>,
    /// Final values of `&mut` parameters, when the function returned.
    pub finals: Vec<String>,
    /// The raw trap, to check that it is the failure the obligation predicts.
    pub trap: (zoni_interp::TrapKind, Span, String),
}

impl Replay {
    /// Whether the interpreter failed the way `kind` predicts. If an earlier
    /// failure fires instead, the counterexample shows that failure, not this one.
    pub fn kind_matches(&self, kind: &ObKind, span: Span, fname: &str) -> bool {
        use zoni_interp::TrapKind as T;
        let (t, at, func) = (&self.trap.0, self.trap.1, self.trap.2.as_str());
        let trap = |want: T| *t == want && at == span;
        match kind {
            ObKind::Overflow(_) => trap(T::Overflow),
            ObKind::DivZero => trap(T::DivisionByZero),
            ObKind::Shift => trap(T::ShiftOverflow),
            ObKind::Bounds | ObKind::SubSlice => trap(T::OutOfBounds),
            ObKind::Unwrap => trap(T::UnwrapNone),
            ObKind::Cast => trap(T::CastOutOfRange),
            ObKind::CalleeRequires(callee, _) => *t == T::RequiresViolated && func == callee,
            ObKind::InvariantEntry => trap(T::InvariantEntryViolated) && func == fname,
            ObKind::InvariantPreserved => trap(T::InvariantViolated) && func == fname,
            ObKind::Ensures(_) => trap(T::EnsuresViolated) && func == fname,
            ObKind::Implied(_) => *t == T::EnsuresViolated && func == fname,
            ObKind::WellDefined(k) => self.kind_matches(k, span, fname),
            ObKind::Exact | ObKind::Opaque(_) => false,
            ObKind::Decreases | ObKind::DecreasesCall(_) | ObKind::MeasureInteger => trap(T::DecreasesViolated),
        }
    }
}

impl std::fmt::Display for Replay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.failure)?;
        if let Some(r) = &self.returned {
            write!(f, "; it returned {r}")?;
        }
        if !self.finals.is_empty() {
            write!(f, " leaving {}", self.finals.join(", "))?;
        }
        Ok(())
    }
}

fn replay(m: &Module, fid: FnId, args: Vec<zoni_interp::Value>) -> Option<Replay> {
    let f = &m.functions[fid as usize];
    let mut it = zoni_interp::Interpreter::new(m);
    it.check_contracts = true;
    it.fuel = 10_000_000;
    let t = match it.call(fid, zoni_interp::fresh_copies(&args), Span::DUMMY) {
        Ok(_) => return None,
        Err(t) if t.kind == zoni_interp::TrapKind::FuelExhausted => return None,
        Err(t) => t,
    };
    let mut r = Replay { failure: format!("{} in `{}`", t.kind.describe(), t.function), at: Some(t.span), returned: None, finals: vec![], trap: (t.kind, t.span, t.function.clone()) };
    if t.kind == zoni_interp::TrapKind::EnsuresViolated && t.function == f.name {
        // Run again without contracts to see what the function did.
        let mut it = zoni_interp::Interpreter::new(m);
        it.fuel = 10_000_000;
        if let Ok((v, finals)) = it.call_full(fid, zoni_interp::fresh_copies(&args), Span::DUMMY) {
            r.at = it.stats.last_return;
            r.returned = Some(show_result(m, f, &v));
            for (i, &p) in f.params.iter().enumerate() {
                if f.mode(i) == ParamMode::InOut {
                    if let Some(x) = finals.get(i) {
                        r.finals.push(format!("{} = {}", f.locals[p as usize].name, show_typed(m, &f.locals[p as usize].ty, x)));
                    }
                }
            }
        }
    }
    Some(r)
}

/// A return value, as `Ok(())`/`Err(E.Variant)` for lowered `Result`s.
pub fn show_result(m: &Module, f: &Function, v: &zoni_interp::Value) -> String {
    if let Some((_, vs)) = m.result_errors.iter().find(|(n, _)| n == &f.name) {
        if let zoni_interp::Value::Opt(o) = v {
            return match o {
                None => "Ok(())".into(),
                Some(x) => match x.as_ref() {
                    zoni_interp::Value::Int(k) => format!("Err({})", vs.get(*k as usize).cloned().unwrap_or_else(|| k.to_string())),
                    other => format!("Err({})", show_value(m, other)),
                },
            };
        }
    }
    if f.origin == zoni_core::ir::Origin::TypeScript {
        // `String(-0)` is "0", but a counterexample should show the sign.
        let inner = match v {
            zoni_interp::Value::Opt(Some(x)) => x.as_ref(),
            x => x,
        };
        return match inner {
            zoni_interp::Value::F64(x) if *x == 0.0 && x.is_sign_negative() => "-0".into(),
            _ => zoni_interp::display_js(v),
        };
    }
    show_typed(m, &f.ret, v)
}

/// Render a value with struct and field names.
pub fn show_typed(m: &Module, t: &Ty, v: &zoni_interp::Value) -> String {
    use zoni_interp::Value;
    match (t, v) {
        (Ty::Struct(id), Value::Struct(fs)) => {
            let sd = &m.structs[*id as usize];
            let fields: Vec<String> = sd.fields.iter().zip(fs.iter()).map(|((n, ft), x)| format!("{n}: {}", show_typed(m, ft, x))).collect();
            format!("{} {{ {} }}", sd.name, fields.join(", "))
        }
        (Ty::Option(inner), Value::Opt(Some(x))) => format!("Some({})", show_typed(m, inner, x)),
        // Bytes print as hex; wider elements as a list of numbers.
        (Ty::Slice(e) | Ty::Vec(e), Value::Slice(b, s, l)) if **e != Ty::Int(zoni_core::IntTy::U8) => {
            let shown = (*l).min(32);
            let items: Vec<String> = b.range(*s, shown).iter().map(|x| show_typed(m, e, x)).collect();
            if shown < *l { format!("[{}, …] ({l} elements)", items.join(", ")) } else { format!("[{}]", items.join(", ")) }
        }
        _ => show_value(m, v),
    }
}

pub fn show_value(m: &Module, v: &zoni_interp::Value) -> String {
    use zoni_interp::Value;
    match v {
        Value::Unit => "()".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::F64(f) => f.to_string(),
        Value::Struct(fs) => format!("{{ {} }}", fs.iter().map(|x| show_value(m, x)).collect::<Vec<_>>().join(", ")),
        Value::Opt(None) => "None".into(),
        Value::Opt(Some(x)) => format!("Some({})", show_value(m, x)),
        Value::Slice(b, s, l) => {
            let shown = (*l).min(32);
            let bytes: String = b.range(*s, shown).iter().map(|x| format!("{:02x}", x.as_int())).collect();
            if *l == 0 {
                "hex: (empty)".into()
            } else if shown < *l {
                format!("hex:{bytes}… ({l} bytes)")
            } else {
                format!("hex:{bytes}")
            }
        }
        Value::Vec(b) => format!("vec[{}]", b.len()),
    }
}

/// Map from function name to proof, for reports.
pub fn by_name(proofs: &[FnProof]) -> HashMap<String, &FnProof> {
    proofs.iter().map(|p| (p.name.clone(), p)).collect()
}
