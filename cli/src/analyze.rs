//! `zoni analyze`: a TypeScript compatibility scoreboard.
//!
//! Every function-like declaration under the given paths is checked as if
//! it began with `"use native"` (files are not changed), and taken as far
//! through the pipeline as it goes: eligible (the native checker accepts
//! it), lowered to Core, compiled (the Core checker and number lowering
//! accept it), optionally built with the C backend (`--build`) and proved
//! (`--prove`). Each rejection is classified, and the classes are ranked
//! by how many functions they block and how many they alone block.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::{Value, json};
use zoni_core::SourceFile;
use zoni_ts::analyze::{self as az, Blocker};

pub struct Options {
    pub paths: Vec<PathBuf>,
    pub json: bool,
    pub functions: bool,
    pub build: bool,
    pub cc: String,
    pub prove: bool,
    pub timeout: u32,
    pub include_tests: bool,
    pub include_node_modules: bool,
    pub include_dts: bool,
}

/// Directories of tests and test fixtures, skipped unless `--include-tests`.
const TEST_DIRS: &[&str] = &["test", "tests", "__tests__", "__test__", "__mocks__", "__fixtures__", "fixtures", "fixture", "spec", "specs", "e2e", "testdata", "test-utils", "testing"];
/// Directories of generated output.
const GENERATED_DIRS: &[&str] = &["dist", "coverage"];

/// `a.test.ts`, `a.spec.ts`, `a_test.ts`, or `test.ts`/`tests.ts`/`spec.ts`
/// (also with more extensions, as in `test.tp.ts`).
fn is_test_file(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("");
    [".test.", ".spec.", ".test-d.", ".bench."].iter().any(|m| name.contains(m))
        || stem.ends_with("_test")
        || ["test", "tests", "spec"].contains(&stem)
}

fn is_dts(name: &str) -> bool {
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts") || name.ends_with(".d.tsx")
}

fn is_ts(name: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| name.ends_with(e))
}

#[derive(Default)]
struct Walk {
    files: Vec<PathBuf>,
    skipped: BTreeMap<&'static str, usize>,
}

fn walk(dir: &Path, o: &Options, w: &mut Walk) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        *w.skipped.entry("unreadable directories").or_default() += 1;
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            if name.starts_with('.') {
                continue;
            }
            if name == "node_modules" && !o.include_node_modules {
                *w.skipped.entry("node_modules directories").or_default() += 1;
            } else if TEST_DIRS.contains(&name.as_str()) && !o.include_tests {
                *w.skipped.entry("test or fixture directories").or_default() += 1;
            } else if GENERATED_DIRS.contains(&name.as_str()) {
                *w.skipped.entry("generated-output directories (dist, coverage)").or_default() += 1;
            } else {
                walk(&p, o, w);
            }
        } else if ft.is_file() && is_ts(&name) {
            if is_dts(&name) && !o.include_dts {
                *w.skipped.entry("declaration files").or_default() += 1;
            } else if is_test_file(&name) && !o.include_tests {
                *w.skipped.entry("test files").or_default() += 1;
            } else {
                w.files.push(p);
            }
        }
    }
}

/// One candidate and how far it got.
struct FnResult {
    root: usize,
    file: String,
    line: usize,
    name: String,
    kind: &'static str,
    exported: bool,
    has_contract: bool,
    own: Vec<Blocker>,
    /// Candidates it calls that are not eligible.
    via: Vec<String>,
    /// Every reason blocking it, its own and its callees'.
    reasons: BTreeSet<(&'static str, String)>,
    /// Uses of rejected bindings were skipped, here or in a callee, so
    /// there may be blockers that were not seen.
    hidden: bool,
    hidden_uses: usize,
    eligible: bool,
    lowered: bool,
    compiled: bool,
    built: Option<bool>,
    proved: Option<bool>,
    /// The number of proof obligations (`--prove`): with no contract, only
    /// trap freedom, and possibly none, in which case `proved` is vacuous.
    obligations: Option<usize>,
    verified: Option<bool>,
    /// Why a later stage failed, for an eligible function.
    stage_error: Option<String>,
}

#[derive(Default)]
struct RootStats {
    path: String,
    files: usize,
    skipped: BTreeMap<&'static str, usize>,
    syntax_errors: Vec<String>,
    unreadable: usize,
    constructors: usize,
}

/// Every candidate in `set` that reaches one in `bad` through calls.
fn callers_of(bad: &BTreeSet<String>, set: &BTreeSet<String>, callees: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    let mut out = bad.clone();
    loop {
        let more: Vec<String> =
            set.iter().filter(|f| !out.contains(*f) && callees.get(*f).is_some_and(|cs| cs.iter().any(|c| out.contains(c)))).cloned().collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

/// `f` and everything it calls.
fn closure_of(f: &str, callees: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    let mut out = BTreeSet::from([f.to_string()]);
    let mut todo = vec![f.to_string()];
    while let Some(g) = todo.pop() {
        for c in callees.get(&g).into_iter().flatten() {
            if out.insert(c.clone()) {
                todo.push(c.clone());
            }
        }
    }
    out
}

struct Tools {
    cc: Option<String>,
    z3: Option<String>,
    tmp: PathBuf,
    timeout: u32,
}

/// The candidate whose span is the smallest containing `span`.
fn owner<'a>(fa: &'a az::FileAnalysis, span: zoni_core::Span) -> Option<&'a str> {
    fa.functions
        .iter()
        .filter(|f| f.candidate.span.lo <= span.lo && span.hi <= f.candidate.span.hi)
        .min_by_key(|f| f.candidate.span.hi - f.candidate.span.lo)
        .map(|f| f.candidate.name.as_str())
}

fn compile_c(module: &zoni_core::Module, cc: &str, path: &Path) -> Result<(), String> {
    let c = zoni_backend_c::emit(module).map_err(|e| format!("C backend: {}", e.0))?;
    let c_path = path.with_extension("c");
    std::fs::write(&c_path, &c).map_err(|e| format!("cannot write {}: {e}", c_path.display()))?;
    let out = Command::new(cc).args(["-O2", "-std=gnu11", "-fwrapv", "-w", "-c", "-o"]).arg(path.with_extension("o")).arg(&c_path).output();
    let _ = std::fs::remove_file(&c_path);
    let _ = std::fs::remove_file(path.with_extension("o"));
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!("{cc}: {}", String::from_utf8_lossy(&o.stderr).lines().find(|l| l.contains("error")).unwrap_or("failed"))),
        Err(e) => Err(format!("cannot run {cc}: {e}")),
    }
}

/// Take the eligible candidates of one file through the later stages.
fn stages(src: &SourceFile, fa: &az::FileAnalysis, results: &mut [FnResult], o: &Options, tools: &Tools, file_no: usize) {
    let index: BTreeMap<&str, usize> = fa.functions.iter().enumerate().map(|(i, f)| (f.candidate.name.as_str(), i)).collect();
    let callees: BTreeMap<String, BTreeSet<String>> = fa.functions.iter().map(|f| (f.candidate.name.clone(), f.callees.clone())).collect();
    let mut sel: BTreeSet<String> = fa.functions.iter().zip(results.iter()).filter(|(_, r)| r.eligible).map(|(f, _)| f.candidate.name.clone()).collect();
    let set_error = |results: &mut [FnResult], name: &str, e: String| {
        if let Some(&i) = index.get(name) {
            results[i].stage_error.get_or_insert(e);
        }
    };
    // Lower with the normal checker. Errors here mean the analysis and the
    // checker disagree, or the Core checker rejected the translation.
    let mut core_failed = BTreeSet::new();
    let mut module = None;
    while !sel.is_empty() {
        let out = az::lower_selected(src, &sel);
        let errs: Vec<&zoni_core::Diagnostic> = out.diagnostics.iter().filter(|d| d.is_error()).collect();
        if errs.is_empty() {
            module = Some(out.module);
            break;
        }
        let mut bad = BTreeSet::new();
        for d in errs {
            let what = format!("{} {}", d.code, d.message);
            match owner(fa, d.span).filter(|n| sel.contains(*n)) {
                Some(n) => {
                    if d.code.starts_with("ZC") {
                        core_failed.insert(n.to_string());
                    }
                    set_error(results, n, what);
                    bad.insert(n.to_string());
                }
                None => {
                    for n in &sel {
                        set_error(results, n, what.clone());
                    }
                    bad.extend(sel.iter().cloned());
                }
            }
        }
        let gone = callers_of(&bad, &sel, &callees);
        for n in &gone {
            if !bad.contains(n) {
                set_error(results, n, "calls a function that failed a later stage".into());
            }
            // A function rejected only by the Core checker was lowered.
            if let Some(&i) = index.get(n.as_str()) {
                if core_failed.contains(n) {
                    results[i].lowered = true;
                }
            }
        }
        sel.retain(|n| !gone.contains(n));
    }
    for n in &sel {
        results[index[n.as_str()]].lowered = true;
    }
    // Number lowering, then the Core checker again.
    while let Some(m) = module.take() {
        if sel.is_empty() {
            break;
        }
        let (lowered, _) = zoni_codegen::numbers::lower_numbers(&m);
        let errs: Vec<zoni_core::Diagnostic> = zoni_core::check::check_module(&lowered).into_iter().filter(|d| d.is_error()).collect();
        if errs.is_empty() {
            module = Some(m);
            break;
        }
        let mut bad = BTreeSet::new();
        for d in &errs {
            let what = format!("after number lowering: {} {}", d.code, d.message);
            match owner(fa, d.span).filter(|n| sel.contains(*n)) {
                Some(n) => {
                    set_error(results, n, what);
                    bad.insert(n.to_string());
                }
                None => {
                    for n in &sel {
                        set_error(results, n, what.clone());
                    }
                    bad.extend(sel.iter().cloned());
                }
            }
        }
        let gone = callers_of(&bad, &sel, &callees);
        sel.retain(|n| !gone.contains(n));
        if !sel.is_empty() {
            let out = az::lower_selected(src, &sel);
            if out.has_errors() {
                break;
            }
            module = Some(out.module);
        }
    }
    let Some(module) = module else { return };
    for n in &sel {
        results[index[n.as_str()]].compiled = true;
    }
    if o.build {
        if let Some(cc) = &tools.cc {
            let path = tools.tmp.join(format!("f{file_no}"));
            let whole = compile_c(&zoni_codegen::numbers::lower_numbers(&module).0, cc, &path);
            for n in &sel {
                // On failure, build each function with its callees alone.
                let r = match &whole {
                    Ok(()) => Ok(()),
                    Err(_) => {
                        let out = az::lower_selected(src, &closure_of(n, &callees));
                        compile_c(&zoni_codegen::numbers::lower_numbers(&out.module).0, cc, &path)
                    }
                };
                let i = index[n.as_str()];
                results[i].built = Some(r.is_ok());
                if let Err(e) = r {
                    results[i].stage_error.get_or_insert(e);
                }
            }
        }
    }
    if o.prove {
        if let Some(z3) = &tools.z3 {
            let opts = zoni_prove::Options { z3: z3.clone(), timeout_ms: tools.timeout, inline_depth: 4, dump: None, stop_at_failure: false, rlimit: 0, early_exit: None, retry_as_doubles: false };
            for (fid, f) in module.functions.iter().enumerate() {
                let Some(&i) = index.get(f.name.as_str()) else { continue };
                let p = zoni_prove::prove_function(&module, fid as u32, &opts);
                let proved = p.all_proved();
                results[i].proved = Some(proved);
                results[i].obligations = Some(p.obligations.len());
                results[i].verified = Some(proved && results[i].has_contract && !p.obligations.is_empty());
            }
        }
    }
}

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("--version").output().is_ok_and(|o| o.status.success())
}

pub fn run(o: Options) -> ExitCode {
    let tools = Tools {
        cc: (o.build && have(&o.cc)).then(|| o.cc.clone()),
        z3: if o.prove { zoni_prove::z3::find() } else { None },
        tmp: std::env::temp_dir().join(format!("zoni-analyze-{}", std::process::id())),
        timeout: o.timeout,
    };
    if tools.cc.is_some() {
        let _ = std::fs::create_dir_all(&tools.tmp);
    }
    let mut roots = vec![];
    let mut results: Vec<FnResult> = vec![];
    let mut file_no = 0;
    for (ri, root) in o.paths.iter().enumerate() {
        let mut stats = RootStats { path: root.display().to_string(), ..Default::default() };
        let mut w = Walk::default();
        match std::fs::metadata(root) {
            Ok(m) if m.is_dir() => walk(root, &o, &mut w),
            Ok(_) => w.files.push(root.clone()),
            Err(e) => {
                eprintln!("error: cannot read {}: {e}", root.display());
                return ExitCode::from(2);
            }
        }
        stats.skipped = w.skipped;
        for path in &w.files {
            let rel = match path.strip_prefix(root) {
                Ok(r) if !r.as_os_str().is_empty() => r.display().to_string(),
                _ => path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            };
            let Ok(text) = std::fs::read_to_string(path) else {
                stats.unreadable += 1;
                continue;
            };
            stats.files += 1;
            file_no += 1;
            let src = SourceFile::new(path.display().to_string(), text);
            let fa = az::analyze_file(&src);
            if let Some(d) = &fa.syntax_error {
                let (l, c) = src.line_col(d.span.lo);
                stats.syntax_errors.push(format!("{rel}:{l}:{c}: {}", d.message));
                continue;
            }
            stats.constructors += fa.constructors;
            // Blockers through calls, to a fixed point.
            let index: BTreeMap<&str, usize> = fa.functions.iter().enumerate().map(|(i, f)| (f.candidate.name.as_str(), i)).collect();
            let mut reasons: Vec<BTreeSet<(&'static str, String)>> =
                fa.functions.iter().map(|f| f.blockers.iter().map(|b| (b.code, b.reason.clone())).collect()).collect();
            let mut hidden: Vec<bool> = fa.functions.iter().map(|f| f.hidden_uses > 0).collect();
            loop {
                let mut changed = false;
                for (i, f) in fa.functions.iter().enumerate() {
                    for c in &f.callees {
                        let Some(&j) = index.get(c.as_str()) else { continue };
                        if j == i {
                            continue;
                        }
                        if hidden[j] && !hidden[i] && !reasons[j].is_empty() {
                            hidden[i] = true;
                            changed = true;
                        }
                        let add: Vec<_> = reasons[j].iter().filter(|r| !reasons[i].contains(*r)).cloned().collect();
                        if !add.is_empty() {
                            changed = true;
                            reasons[i].extend(add);
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
            let start = results.len();
            for ((f, r), &h) in fa.functions.iter().zip(reasons.iter()).zip(hidden.iter()) {
                let via = f.callees.iter().filter_map(|c| index.get(c.as_str())).filter(|&&j| !reasons[j].is_empty()).map(|&j| fa.functions[j].candidate.display.clone()).collect();
                results.push(FnResult {
                    root: ri,
                    file: rel.clone(),
                    line: src.line_col(f.candidate.span.lo).0 as usize,
                    name: f.candidate.display.clone(),
                    kind: f.candidate.kind,
                    exported: f.candidate.exported,
                    has_contract: f.candidate.has_contract,
                    own: f.blockers.clone(),
                    via,
                    reasons: r.clone(),
                    hidden: h,
                    hidden_uses: f.hidden_uses,
                    eligible: r.is_empty(),
                    lowered: false,
                    compiled: false,
                    built: None,
                    proved: None,
                    obligations: None,
                    verified: None,
                    stage_error: None,
                });
            }
            stages(&src, &fa, &mut results[start..], &o, &tools, file_no);
        }
        roots.push(stats);
    }
    let _ = std::fs::remove_dir_all(&tools.tmp);
    results.sort_by(|a, b| (a.root, &a.file, a.line, &a.name).cmp(&(b.root, &b.file, b.line, &b.name)));
    let report = Report::new(&o, &tools, roots, results);
    if o.json {
        println!("{}", serde_json::to_string_pretty(&report.json()).unwrap());
    } else {
        print!("{}", report.text());
    }
    ExitCode::SUCCESS
}

#[derive(Default, Clone, Copy)]
struct Counts {
    functions: usize,
    eligible: usize,
    lowered: usize,
    compiled: usize,
    built: usize,
    proved: usize,
    /// Proved, with at least one obligation.
    proved_nonvacuous: usize,
    verified: usize,
    with_contract: usize,
}

impl Counts {
    fn add(&mut self, r: &FnResult) {
        self.functions += 1;
        self.eligible += r.eligible as usize;
        self.lowered += r.lowered as usize;
        self.compiled += r.compiled as usize;
        self.built += (r.built == Some(true)) as usize;
        self.proved += (r.proved == Some(true)) as usize;
        self.proved_nonvacuous += (r.proved == Some(true) && r.obligations.is_some_and(|n| n > 0)) as usize;
        self.verified += (r.verified == Some(true)) as usize;
        self.with_contract += r.has_contract as usize;
    }
}

struct Ranked {
    code: &'static str,
    reason: String,
    blocks: usize,
    own: usize,
    only: usize,
    /// `only`, and nothing was hidden by skipped uses.
    clean: usize,
    details: Vec<(String, usize)>,
}

struct Report<'o> {
    o: &'o Options,
    build: String,
    prove: String,
    roots: Vec<RootStats>,
    per_root: Vec<Counts>,
    total: Counts,
    results: Vec<FnResult>,
    ranked: Vec<Ranked>,
    codes: Vec<(&'static str, usize, usize)>,
    via_only: usize,
    /// Greedy: support one reason at a time, the one that makes the most
    /// functions eligible (then the one blocking most), and count.
    roadmap: Vec<Step>,
    /// Functions by number of distinct reasons blocking them (1, 2, 3, 4, 5+).
    histogram: [usize; 5],
}

struct Step {
    code: &'static str,
    reason: String,
    unlocked: usize,
    /// Of `unlocked`, those with no skipped uses.
    clean: usize,
    eligible: usize,
}

fn roadmap(results: &[FnResult], eligible: usize) -> Vec<Step> {
    let mut sets: Vec<(&BTreeSet<(&'static str, String)>, bool)> = results.iter().filter(|r| !r.eligible).map(|r| (&r.reasons, r.hidden)).collect();
    let mut supported: BTreeSet<(&'static str, String)> = BTreeSet::new();
    let mut steps = vec![];
    let mut total = eligible;
    while steps.len() < 25 && !sets.is_empty() {
        let mut score: BTreeMap<&(&'static str, String), (usize, usize)> = BTreeMap::new();
        for (set, _) in &sets {
            let missing: Vec<_> = set.iter().filter(|k| !supported.contains(*k)).collect();
            for k in &missing {
                let e = score.entry(*k).or_default();
                e.1 += 1;
                if missing.len() == 1 {
                    e.0 += 1;
                }
            }
        }
        let Some((best, (unlocked, _))) = score.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0))) else { break };
        let best = best.clone();
        supported.insert(best.clone());
        let clean = sets.iter().filter(|(set, hidden)| !hidden && set.iter().all(|k| supported.contains(k))).count();
        sets.retain(|(set, _)| !set.iter().all(|k| supported.contains(k)));
        total += unlocked;
        steps.push(Step { code: best.0, reason: best.1, unlocked, clean, eligible: total });
    }
    steps
}

fn pct(n: usize, d: usize) -> String {
    if d == 0 { "-".into() } else { format!("{:.1}%", 100.0 * n as f64 / d as f64) }
}

impl<'o> Report<'o> {
    fn new(o: &'o Options, tools: &Tools, roots: Vec<RootStats>, results: Vec<FnResult>) -> Self {
        let build = match (o.build, &tools.cc) {
            (false, _) => "not attempted (pass --build)".to_string(),
            (true, None) => format!("not attempted ({} not found)", o.cc),
            (true, Some(cc)) => format!("C backend, {cc} -O2 -c"),
        };
        let prove = match (o.prove, &tools.z3) {
            (false, _) => "not attempted (pass --prove, with z3 on PATH or ZONI_Z3)".to_string(),
            (true, None) => "not attempted (z3 not found; set ZONI_Z3)".to_string(),
            (true, Some(_)) => format!("zoni prove (Z3, {} ms per obligation)", o.timeout),
        };
        let mut per_root = vec![Counts::default(); roots.len()];
        let mut total = Counts::default();
        for r in &results {
            per_root[r.root].add(r);
            total.add(r);
        }
        // Rank the reasons.
        let mut by: BTreeMap<(&'static str, String), (usize, usize, usize, usize, BTreeMap<String, usize>)> = BTreeMap::new();
        let mut by_code: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
        let mut via_only = 0;
        for r in results.iter().filter(|r| !r.eligible) {
            let own: BTreeSet<(&'static str, String)> = r.own.iter().map(|b| (b.code, b.reason.clone())).collect();
            if own.is_empty() {
                via_only += 1;
            }
            for k in &r.reasons {
                let e = by.entry(k.clone()).or_default();
                e.0 += 1;
                if own.contains(k) {
                    e.1 += 1;
                }
                if r.reasons.len() == 1 {
                    e.2 += 1;
                    if !r.hidden {
                        e.3 += 1;
                    }
                }
            }
            let mut seen = BTreeSet::new();
            for b in &r.own {
                if !b.detail.is_empty() && seen.insert((b.code, b.reason.clone(), b.detail.clone())) {
                    *by.entry((b.code, b.reason.clone())).or_default().4.entry(b.detail.clone()).or_default() += 1;
                }
            }
            let codes: BTreeSet<&'static str> = r.reasons.iter().map(|k| k.0).collect();
            for c in &codes {
                let e = by_code.entry(c).or_default();
                e.0 += 1;
                if codes.len() == 1 {
                    e.1 += 1;
                }
            }
        }
        let mut ranked: Vec<Ranked> = by
            .into_iter()
            .map(|((code, reason), (blocks, own, only, clean, details))| {
                let mut details: Vec<(String, usize)> = details.into_iter().collect();
                details.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                details.truncate(5);
                Ranked { code, reason, blocks, own, only, clean, details }
            })
            .collect();
        ranked.sort_by(|a, b| b.blocks.cmp(&a.blocks).then(b.only.cmp(&a.only)).then(a.code.cmp(b.code)).then_with(|| a.reason.cmp(&b.reason)));
        let mut codes: Vec<(&'static str, usize, usize)> = by_code.into_iter().map(|(c, (b, u))| (c, b, u)).collect();
        codes.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(b.0)));
        let mut histogram = [0; 5];
        for r in results.iter().filter(|r| !r.eligible) {
            histogram[r.reasons.len().clamp(1, 5) - 1] += 1;
        }
        let roadmap = roadmap(&results, total.eligible);
        Report { o, build, prove, roots, per_root, total, results, ranked, codes, via_only, roadmap, histogram }
    }

    fn opt(&self, attempted: bool, n: usize) -> String {
        if attempted { n.to_string() } else { "n/a".into() }
    }

    fn text(&self) -> String {
        use std::fmt::Write;
        let built = self.build.starts_with("C backend");
        let proved = self.prove.starts_with("zoni prove");
        let mut s = String::new();
        writeln!(s, "zoni analyze: every function-like declaration, checked as if it began with \"use native\"\n").unwrap();
        let w = self.roots.iter().map(|r| r.path.len()).max().unwrap_or(4).max(5);
        writeln!(s, "{:<w$}  {:>6}  {:>9}  {:>15}  {:>7}  {:>8}  {:>6}  {:>8}", "root", "files", "functions", "eligible", "lowered", "compiled", "built", "verified").unwrap();
        let mut row = |name: &str, files: usize, c: &Counts| {
            writeln!(
                s,
                "{:<w$}  {:>6}  {:>9}  {:>15}  {:>7}  {:>8}  {:>6}  {:>8}",
                name,
                files,
                c.functions,
                format!("{} ({})", c.eligible, pct(c.eligible, c.functions)),
                c.lowered,
                c.compiled,
                self.opt(built, c.built),
                self.opt(proved, c.verified)
            )
            .unwrap();
        };
        for (r, c) in self.roots.iter().zip(&self.per_root) {
            row(&r.path, r.files, c);
        }
        if self.roots.len() > 1 {
            row("total", self.roots.iter().map(|r| r.files).sum(), &self.total);
        }
        writeln!(s).unwrap();
        writeln!(s, "eligible  accepted by the native checker (with every function it calls)").unwrap();
        writeln!(s, "lowered   translated to Core").unwrap();
        writeln!(s, "compiled  accepted by the Core checker, before and after number lowering").unwrap();
        writeln!(s, "built     {}", self.build).unwrap();
        writeln!(s, "verified  has a `requires`/`ensures` contract and every obligation is proved: {}", self.prove).unwrap();
        if proved {
            writeln!(
                s,
                "          every obligation proved (with or without a contract): {}, of which {} have at least one obligation",
                self.total.proved, self.total.proved_nonvacuous
            )
            .unwrap();
        }
        writeln!(s, "          functions with a contract: {}", self.total.with_contract).unwrap();
        let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();
        for r in &self.roots {
            for (k, v) in &r.skipped {
                *skipped.entry(k).or_default() += v;
            }
        }
        let constructors: usize = self.roots.iter().map(|r| r.constructors).sum();
        let syntax: Vec<&String> = self.roots.iter().flat_map(|r| &r.syntax_errors).collect();
        writeln!(s).unwrap();
        if !skipped.is_empty() {
            let list: Vec<String> = skipped.iter().map(|(k, v)| format!("{v} {k}")).collect();
            writeln!(s, "skipped: {}", list.join(", ")).unwrap();
        }
        writeln!(s, "not analyzed: {constructors} class constructors").unwrap();
        if !syntax.is_empty() {
            writeln!(s, "files that do not parse ({}), not counted:", syntax.len()).unwrap();
            for e in &syntax {
                writeln!(s, "  {e}").unwrap();
            }
        }
        let blocked = self.total.functions - self.total.eligible;
        writeln!(s, "\nBlockers of the {blocked} functions that are not eligible").unwrap();
        writeln!(s, "  blocks  functions it blocks, in their own code or in a function they call").unwrap();
        writeln!(s, "  own     functions where it appears in their own code").unwrap();
        writeln!(s, "  only    functions it alone blocks: eligible if it were supported, unless that uncovers more").unwrap();
        writeln!(s, "  clean   of those, functions where no use of a rejected binding was skipped (less likely to uncover more)").unwrap();
        writeln!(s, "  {} functions are blocked only through the functions they call\n", self.via_only).unwrap();
        writeln!(s, "{:>4}  {:>6}  {:>6}  {:>6}  {:>6}  {:<7} reason", "rank", "blocks", "own", "only", "clean", "code").unwrap();
        for (i, r) in self.ranked.iter().enumerate() {
            writeln!(s, "{:>4}  {:>6}  {:>6}  {:>6}  {:>6}  {:<7} {}", i + 1, r.blocks, r.own, r.only, r.clean, r.code, r.reason).unwrap();
            if !r.details.is_empty() {
                let d: Vec<String> = r.details.iter().map(|(d, n)| format!("{d} ({n})")).collect();
                writeln!(s, "{:>44}e.g. {}", "", d.join(", ")).unwrap();
            }
        }
        let mut wins: Vec<&Ranked> = self.ranked.iter().filter(|r| r.only > 0).collect();
        wins.sort_by(|a, b| b.only.cmp(&a.only).then(b.blocks.cmp(&a.blocks)).then(a.code.cmp(b.code)).then_with(|| a.reason.cmp(&b.reason)));
        if !wins.is_empty() {
            writeln!(s, "\nBy functions unlocked if supported alone (only, clean)").unwrap();
            for r in wins.iter().take(15) {
                writeln!(s, "  {:>6}  {:>6}  {:<7} {}", r.only, r.clean, r.code, r.reason).unwrap();
            }
        }
        let h = self.histogram;
        writeln!(s, "\nDistinct reasons per blocked function: 1: {}, 2: {}, 3: {}, 4: {}, 5 or more: {}", h[0], h[1], h[2], h[3], h[4]).unwrap();
        writeln!(s, "\nRoadmap: support one reason at a time, each time the one that makes the most functions eligible").unwrap();
        writeln!(s, "(ties: the one that blocks the most). Optimistic: supporting a type can uncover blockers in its uses.").unwrap();
        writeln!(s, "  {:>4}  {:>8}  {:>6}  {:>14}  {:<7} reason", "step", "unlocked", "clean", "eligible", "code").unwrap();
        for (i, st) in self.roadmap.iter().enumerate() {
            writeln!(s, "  {:>4}  {:>8}  {:>6}  {:>14}  {:<7} {}", i + 1, st.unlocked, st.clean, format!("{} ({})", st.eligible, pct(st.eligible, self.total.functions)), st.code, st.reason).unwrap();
        }
        writeln!(s, "\nBy diagnostic code").unwrap();
        writeln!(s, "  {:<7} {:>6}  {:>6}", "code", "blocks", "only").unwrap();
        for (c, b, u) in &self.codes {
            writeln!(s, "  {:<7} {:>6}  {:>6}", c, b, u).unwrap();
        }
        if self.o.functions {
            writeln!(s, "\nFunctions").unwrap();
            for r in &self.results {
                let status = if r.compiled {
                    "compiled"
                } else if r.lowered {
                    "lowered"
                } else if r.eligible {
                    "eligible"
                } else {
                    "blocked"
                };
                writeln!(s, "  {status:<8} {}:{} {} ({})", self.roots[r.root].path_join(&r.file), r.line, r.name, r.kind).unwrap();
                for b in &r.own {
                    writeln!(s, "             {} {}{}", b.code, b.reason, if b.detail.is_empty() { String::new() } else { format!(": {}", b.detail) }).unwrap();
                }
                if !r.via.is_empty() {
                    writeln!(s, "             calls {}", r.via.join(", ")).unwrap();
                }
                if let Some(e) = &r.stage_error {
                    writeln!(s, "             {e}").unwrap();
                }
            }
        }
        s
    }

    fn json(&self) -> Value {
        let built = self.build.starts_with("C backend");
        let proved = self.prove.starts_with("zoni prove");
        let counts = |c: &Counts| {
            json!({
                "functions": c.functions,
                "eligible": c.eligible,
                "lowered": c.lowered,
                "compiled": c.compiled,
                "built": if built { json!(c.built) } else { Value::Null },
                "verified": if proved { json!(c.verified) } else { Value::Null },
                "proved_all_obligations": if proved { json!(c.proved) } else { Value::Null },
                "proved_with_obligations": if proved { json!(c.proved_nonvacuous) } else { Value::Null },
                "with_contract": c.with_contract,
            })
        };
        let roots: Vec<Value> = self
            .roots
            .iter()
            .zip(&self.per_root)
            .map(|(r, c)| {
                json!({
                    "path": r.path,
                    "files": r.files,
                    "skipped": r.skipped,
                    "unreadable_files": r.unreadable,
                    "syntax_errors": r.syntax_errors,
                    "constructors_not_analyzed": r.constructors,
                    "counts": counts(c),
                })
            })
            .collect();
        let blockers: Vec<Value> = self
            .ranked
            .iter()
            .map(|r| {
                json!({
                    "code": r.code,
                    "reason": r.reason,
                    "blocks": r.blocks,
                    "own": r.own,
                    "only": r.only,
                    "clean": r.clean,
                    "details": r.details.iter().map(|(d, n)| json!({"detail": d, "functions": n})).collect::<Vec<_>>(),
                })
            })
            .collect();
        let codes: Vec<Value> = self.codes.iter().map(|(c, b, u)| json!({"code": c, "blocks": b, "only": u})).collect();
        let functions: Vec<Value> = self
            .results
            .iter()
            .map(|r| {
                json!({
                    "root": self.roots[r.root].path,
                    "file": r.file,
                    "line": r.line,
                    "name": r.name,
                    "kind": r.kind,
                    "exported": r.exported,
                    "has_contract": r.has_contract,
                    "eligible": r.eligible,
                    "lowered": r.lowered,
                    "compiled": r.compiled,
                    "built": r.built,
                    "proved_all_obligations": r.proved,
                    "obligations": r.obligations,
                    "verified": r.verified,
                    "blockers": r.own.iter().map(|b| json!({"code": b.code, "reason": b.reason, "detail": b.detail, "message": b.message})).collect::<Vec<_>>(),
                    "blocked_via": r.via,
                    "hidden_uses": r.hidden_uses,
                    "stage_error": r.stage_error,
                })
            })
            .collect();
        json!({
            "zoni_analyze": 1,
            "stages": {"build": self.build, "prove": self.prove},
            "roots": roots,
            "totals": counts(&self.total),
            "not_eligible": self.total.functions - self.total.eligible,
            "blocked_only_via_callees": self.via_only,
            "reasons_per_blocked_function": {"1": self.histogram[0], "2": self.histogram[1], "3": self.histogram[2], "4": self.histogram[3], "5+": self.histogram[4]},
            "roadmap": self.roadmap.iter().map(|st| json!({"code": st.code, "reason": st.reason, "unlocked": st.unlocked, "clean": st.clean, "eligible": st.eligible})).collect::<Vec<_>>(),
            "blockers": blockers,
            "codes": codes,
            "functions": functions,
        })
    }
}

impl RootStats {
    fn path_join(&self, rel: &str) -> String {
        if self.path.ends_with(rel) { self.path.clone() } else { format!("{}/{rel}", self.path.trim_end_matches('/')) }
    }
}
