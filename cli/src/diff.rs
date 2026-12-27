//! `zoni diff`: differential testing across every available execution of the
//! same function: the original TypeScript under Node, the reference
//! interpreter on the Core translation, the interpreter on lowered Core, and
//! native executables.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use zoni_core::{IntTy, Module, SourceFile, Ty};
use zoni_interp::{Interpreter, display_js, display_writes, fresh_copies};

/// One way of running the program.
pub trait Engine {
    fn name(&self) -> String;
    /// Run every case and return one output line per case.
    fn run(&mut self, cases: &[Case]) -> Result<Vec<String>, String>;
}

#[derive(Clone, Debug)]
pub struct Case {
    pub function: String,
    pub args: Vec<String>,
}

impl Case {
    pub fn line(&self) -> String {
        let mut s = self.function.clone();
        for a in &self.args {
            s.push('\t');
            s.push_str(a);
        }
        s
    }
}

pub struct Interp<'m> {
    pub label: &'static str,
    pub module: &'m Module,
}

impl Engine for Interp<'_> {
    fn name(&self) -> String {
        self.label.to_string()
    }
    fn run(&mut self, cases: &[Case]) -> Result<Vec<String>, String> {
        let mut out = vec![];
        for c in cases {
            let (_, f) = self.module.function(&c.function).ok_or_else(|| format!("no function {}", c.function))?;
            let tys = f.param_tys();
            let mut vals = vec![];
            for (t, a) in tys.iter().zip(&c.args) {
                vals.push(crate::parse_arg(t, a)?);
            }
            let mut it = Interpreter::new(self.module);
            it.fuel = 50_000_000;
            let before = fresh_copies(&vals);
            out.push(match it.call_by_name(&c.function, vals.clone()) {
                Ok(v) => display_js(&v) + &display_writes(&before, &vals),
                Err(t) => format!("trap: {}", t.kind.describe()),
            });
        }
        Ok(out)
    }
}

/// Any program speaking the batch protocol on stdin/stdout.
pub struct Process {
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl Engine for Process {
    fn name(&self) -> String {
        self.label.clone()
    }
    fn run(&mut self, cases: &[Case]) -> Result<Vec<String>, String> {
        // A non-terminating case (possible in JavaScript too) must not hang
        // the harness.
        let mut child = Command::new("timeout")
            .arg("120")
            .arg(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.program.display()))?;
        let mut input = String::new();
        for c in cases {
            input.push_str(&c.line());
            input.push('\n');
        }
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        let _ = writer.join();
        if !out.status.success() {
            return Err(format!(
                "{} exited with {}: {}",
                self.label,
                out.status,
                String::from_utf8_lossy(&out.stderr).lines().take(5).collect::<Vec<_>>().join(" | ")
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).lines().map(|s| s.to_string()).collect())
    }
}

pub fn node_engine(file: &Path) -> Process {
    let runner = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/node-runner.mjs");
    Process {
        label: "node".into(),
        program: PathBuf::from("node"),
        args: vec![runner.display().to_string(), file.display().to_string()],
    }
}

/// A Node-API addon loaded by `host` (`node` or `bun`).
pub fn addon_engine(host: &str, lib: &Path, dts: &Path) -> Process {
    let runner = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/addon-runner.mjs");
    Process {
        label: format!("addon-{host}"),
        program: PathBuf::from(host),
        args: vec![runner.display().to_string(), lib.display().to_string(), dts.display().to_string()],
    }
}

/// Deterministic xorshift generator, so failures reproduce.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

pub const NUMBERS: &[&str] = &[
    "0", "-0", "1", "-1", "2", "3", "4", "7", "0.5", "-2.5", "48", "57", "255", "256", "65535", "2147483647",
    "2147483648", "-2147483649", "4294967295", "4294967296", "9007199254740991", "9007199254740993", "1e21",
    "-1e300", "NaN", "Infinity", "-Infinity",
];

pub const BYTES: &[&str] = &[
    "hex:", "hex:00", "hex:ff", "hex:0001", "hex:000102", "hex:00000004", "hex:ffffffff", "hex:7fffffff",
    "hex:80000000", "hex:0102030405", "hex:3132", "hex:313233343536", "hex:39393939393939393939393939393939",
    "hex:2f3a", "hex:00ff00ff00ff",
];

/// Per-function overrides from `// @numbers fn v1 v2 ...` comments.
pub fn number_overrides(src: &SourceFile) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for line in src.text.lines() {
        if let Some(rest) = line.trim().strip_prefix("// @numbers ") {
            let mut it = rest.split_whitespace();
            if let Some(f) = it.next() {
                out.insert(f.to_string(), it.map(|s| s.to_string()).collect());
            }
        }
    }
    out
}

/// Explicit cases from `// @case fn arg arg ...` comments.
pub fn explicit_cases(src: &SourceFile) -> Vec<Case> {
    src.text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("// @case "))
        .filter_map(|rest| {
            let mut it = rest.split_whitespace();
            let f = it.next()?;
            Some(Case { function: f.to_string(), args: it.map(|s| s.to_string()).collect() })
        })
        .collect()
}

/// One argument of type `t` in the command-line form `parse_arg` reads.
/// `numbers` is the pool for `number` (and, when `overridden`, for integer)
/// parameters. Types without a command-line form give `"0"`.
pub fn pick_arg(t: &Ty, numbers: &[String], overridden: bool, rng: &mut Rng) -> String {
    match t {
        Ty::F64 => {
            if overridden || rng.below(4) != 0 {
                numbers[rng.below(numbers.len() as u64) as usize].clone()
            } else {
                let v = rng.below(40) as i64 - 8;
                v.to_string()
            }
        }
        Ty::Bool => if rng.below(2) == 0 { "true" } else { "false" }.to_string(),
        Ty::Int(it) if overridden => {
            let ok: Vec<&String> = numbers.iter().filter(|n| n.parse::<i128>().is_ok_and(|v| it.contains(v))).collect();
            if ok.is_empty() { "0".into() } else { ok[rng.below(ok.len() as u64) as usize].clone() }
        }
        Ty::Int(it) => {
            // Boundary values are where checked arithmetic matters.
            let (lo, hi) = (it.min_value(), it.max_value());
            let v = match rng.below(6) {
                0 => [lo, hi, hi - 1, 0, 1, lo + 1][rng.below(6) as usize].clamp(lo, hi),
                1 => hi - rng.below(1000) as i128,
                2 => lo + rng.below(1000) as i128,
                _ => (rng.below(200) as i128 + lo.max(-100)).clamp(lo, hi),
            };
            v.clamp(lo, hi).to_string()
        }
        Ty::Slice(e) if **e == Ty::Int(IntTy::U8) => {
            if rng.below(3) == 0 {
                let n = rng.below(24) as usize;
                let mut s = String::from("hex:");
                for _ in 0..n {
                    let b = match rng.below(4) {
                        0 => 0x30 + rng.below(10) as u8,
                        1 => 0,
                        _ => rng.below(256) as u8,
                    };
                    s.push_str(&format!("{b:02x}"));
                }
                s
            } else {
                BYTES[rng.below(BYTES.len() as u64) as usize].to_string()
            }
        }
        _ => "0".into(),
    }
}

/// Check that every case calls an exported function with as many
/// arguments as it has parameters, each of a type the command line can
/// pass (a `// @case` line is written by hand).
pub fn check_cases(m: &Module, cases: &[Case]) -> Result<(), String> {
    for c in cases {
        let Some(f) = m.functions.iter().find(|f| f.name == c.function && f.exported) else {
            return Err(format!("`@case {}`: no exported native function `{}`", c.function, c.function));
        };
        let tys = f.param_tys();
        if tys.len() != c.args.len() {
            return Err(format!("`@case {}`: `{}` takes {} arguments, but the case gives {}", c.function, c.function, tys.len(), c.args.len()));
        }
        for (t, a) in tys.iter().zip(&c.args) {
            check_arg(t, a).map_err(|e| format!("`@case {}`: {e}", c.function))?;
        }
    }
    Ok(())
}

/// Check an argument without reading anything: `parse_arg` reads stdin for
/// `-` and a file for `@file`. Standard input is not an argument a case
/// can give (the engines would each need it, and Node reads `-` as NaN).
fn check_arg(t: &Ty, a: &str) -> Result<(), String> {
    match t {
        Ty::Slice(_) if a == "-" => Err("`-` (standard input) cannot be used in a case".into()),
        Ty::Slice(e) if **e == Ty::Int(IntTy::U8) && a.starts_with('@') => Ok(()),
        _ => crate::parse_arg(t, a).map(|_| ()),
    }
}

/// Generate cases for every exported native function.
pub fn generate_cases(m: &Module, src: &SourceFile, per_fn: usize, seed: u64) -> Vec<Case> {
    let overrides = number_overrides(src);
    let mut rng = Rng::new(seed);
    let mut cases = explicit_cases(src);
    for f in &m.functions {
        if !f.exported {
            continue;
        }
        let tys = f.param_tys();
        // Structs and in-out parameters have no command-line form; drive
        // such functions through scalar entry points.
        // Neither do options (`number | undefined`).
        if tys.iter().any(|t| matches!(t, Ty::Struct(_) | Ty::Option(_))) || (0..tys.len()).any(|i| f.mode(i) != zoni_core::ParamMode::Value) {
            continue;
        }
        let numbers: Vec<String> =
            overrides.get(&f.name).cloned().unwrap_or_else(|| NUMBERS.iter().map(|s| s.to_string()).collect());
        let overridden = overrides.contains_key(&f.name);
        let pick = |t: &Ty, rng: &mut Rng| pick_arg(t, &numbers, overridden, rng);
        // Exhaustive over small domains, sampled otherwise.
        let mut seen = std::collections::HashSet::new();
        let mut tries = 0;
        while seen.len() < per_fn && tries < per_fn * 4 {
            tries += 1;
            let args: Vec<String> = tys.iter().map(|t| pick(t, &mut rng)).collect();
            if seen.insert(args.clone()) {
                cases.push(Case { function: f.name.clone(), args });
            }
        }
    }
    cases
}

pub struct Mismatch {
    pub case: Case,
    pub outputs: Vec<(String, String)>,
}

/// Run all engines and report cases where any output differs from the first.
pub fn compare(engines: &mut [Box<dyn Engine + '_>], cases: &[Case]) -> Result<Vec<Mismatch>, String> {
    let mut results = vec![];
    for e in engines.iter_mut() {
        let r = e.run(cases)?;
        if r.len() != cases.len() {
            return Err(format!("{} produced {} results for {} cases", e.name(), r.len(), cases.len()));
        }
        results.push((e.name(), r));
    }
    let mut mismatches = vec![];
    for (i, c) in cases.iter().enumerate() {
        let first = &results[0].1[i];
        if results.iter().any(|(_, r)| !equivalent(&r[i], first)) {
            mismatches.push(Mismatch { case: c.clone(), outputs: results.iter().map(|(n, r)| (n.clone(), r[i].clone())).collect() });
        }
    }
    Ok(mismatches)
}

/// Outputs agree if they are identical, or both are resource exhaustion
/// (a JavaScript RangeError from deep recursion and a Core stack trap).
fn equivalent(a: &str, b: &str) -> bool {
    let exhausted = |s: &str| s == "throw: RangeError" || s == "trap: call depth limit exceeded";
    a == b || (exhausted(a) && exhausted(b))
}
