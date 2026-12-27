use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod analyze;
mod challenge;
mod diff;
mod mutate;
mod paths;
mod project;
mod scratch;
mod strict;
use zoni_core::{SourceFile, Ty};
use zoni_interp::{Interpreter, Value};

#[derive(Parser)]
#[command(name = "zoni", version, about = "Native TypeScript with inspectable evidence")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check which functions are eligible for native compilation.
    Check {
        file: PathBuf,
        /// Emit diagnostics as JSON lines.
        #[arg(long)]
        json: bool,
    },
    /// Print the Zoni Core translation of the native functions.
    Core {
        file: PathBuf,
        /// Apply proof-justified number lowering first.
        #[arg(long)]
        lower: bool,
    },
    /// Differential test: run generated cases through Node, the Core
    /// interpreter, lowered Core and native builds, and report disagreements.
    Diff {
        file: PathBuf,
        /// Cases per exported function.
        #[arg(long, default_value_t = 200)]
        cases: usize,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Skip Node (for machines without it).
        #[arg(long)]
        no_node: bool,
        /// Also build and compare the native executable (C backend).
        #[arg(long)]
        native: bool,
        /// Also build and compare the Rattle backend's output, compiled as
        /// Rust with rustc.
        #[arg(long)]
        rust: bool,
        /// Also build and compare the Rattle backend's output, compiled by
        /// Rattle (needs ZONI_RATTLE).
        #[arg(long)]
        rattle: bool,
        /// Also compare a proved Rattle build (Bazel; slow the first time).
        #[arg(long)]
        rattle_proved: bool,
        /// Also build the Node-API addon (`--target node`) and compare it
        /// loaded in Node.
        #[arg(long)]
        addon: bool,
        /// Also compare the addon loaded in Bun (needs `bun`).
        #[arg(long)]
        addon_bun: bool,
    },
    /// Check effect and resource budgets, and print the evidence report.
    Verify {
        file: PathBuf,
        #[arg(long)]
        json: bool,
        /// Save the evidence, fingerprinted, to this file.
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Check whether saved evidence still describes the code.
    ///
    /// Evidence is tied to a fingerprint of each function's Core and of
    /// everything it calls. Editing a function, or any callee, makes its
    /// saved claims stale. Exits non-zero when anything is stale.
    Evidence {
        /// A file written by `zoni verify --save`.
        evidence: PathBuf,
        /// The source to compare with (defaults to the one recorded).
        file: Option<PathBuf>,
    },
    /// Compile the native functions to a standalone executable or a
    /// Node-API addon.
    ///
    /// The executable runs one call (`./out readLength hex:ffffffff`) or a
    /// batch of `function<TAB>args` lines from stdin. It contains no
    /// JavaScript engine.
    ///
    /// Without FILE, builds every `[[build]]` of the nearest `zoni.toml` in
    /// the current directory or a parent, up to the repository's root (the
    /// first directory with `.git`) or $HOME, and owned by the current user
    /// (docs/PROJECT.md), or the one `--name` selects. Its keys: `source`, `output` (both required, relative
    /// to the file), `name`, `target`, `backend`, `strict`, `proved`,
    /// `evidence`, `trap_proofs`, `cc`, `opt`. Any other key is an error.
    /// Flags given here override the file's settings, but a flag that would
    /// drop `strict` or `proved` fails unless `--allow-weaker` is given too.
    ///
    /// Generated sources and objects are written to a private temporary
    /// directory, never next to the output, unless `--emit-c` asks for them.
    /// The source, the output, the evidence, the declarations and the
    /// emitted source must be five different files.
    Build {
        /// The `.ts` or `.zn` file. Omit it to build from `zoni.toml`.
        file: Option<PathBuf>,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Skip proof-justified number lowering.
        #[arg(long)]
        no_lower: bool,
        /// Also write the generated source next to the output, with the
        /// extension `.c` (C backend), `.rs` (`rust`) or `.rt` (`rattle`).
        /// An existing file of that name is replaced only if zoni generated
        /// it and it is not a symbolic link; otherwise the build fails before
        /// writing anything. Not available with `--proved`.
        #[arg(long)]
        emit_c: bool,
        /// C compiler to use [default: clang].
        #[arg(long)]
        cc: Option<String>,
        /// The C compiler's optimization level: -O0, -O1, -O2 (the default),
        /// -O3, -Os, -Oz or -Og. Other flags are refused (`-Ofast` changes
        /// floating-point semantics; `-D` could redefine runtime guards).
        #[arg(long)]
        opt: Option<String>,
        /// `c` (Clang, the default), `rust` (the Rattle backend's output
        /// built with rustc) or `rattle` (built with Rattle at -O3; set
        /// ZONI_RATTLE).
        #[arg(long)]
        backend: Option<String>,
        /// With `--backend rattle`: a proved, optimized build through
        /// Rattle's Bazel rules (needs ZONI_RATTLE and `bazel`, or
        /// ZONI_BAZEL). Rattle then proves the executable memory safe.
        #[arg(long)]
        proved: bool,
        /// With `--backend c`: keep every run-time check. By default, when
        /// Z3 is available, functions it proves trap-free after number
        /// lowering are compiled without the checks the proof covers.
        #[arg(long)]
        no_trap_proofs: bool,
        /// Fail (and remove the executable) unless every guarantee the
        /// source requests is established: `requires`/`ensures` proved,
        /// `panics never`, declared effects and allocation budgets, and with
        /// `--backend rattle --proved` every contract clause proved about the
        /// compiled code. Unproved, refuted, unsupported, vacuous and
        /// weakened obligations all fail.
        #[arg(long)]
        strict: bool,
        /// Build without the `strict = true` of zoni.toml (needs
        /// `--allow-weaker`).
        #[arg(long, conflicts_with = "strict")]
        no_strict: bool,
        /// Write the build's evidence (JSON): per function, partial
        /// correctness, termination, trap freedom, memory safety and the
        /// contract about the compiled code, each with what established it,
        /// plus the source and executable hashes and the trusted base.
        #[arg(long)]
        evidence: Option<PathBuf>,
        /// `exe` (an executable, the default) or `node` (with `--backend c`:
        /// a Node-API addon that Node and Bun load with `require`, written
        /// to `-o` exactly as given, by default FILE with the extension
        /// `.node`; plus TypeScript declarations next to it with the
        /// extension `.d.ts`, which never replace a `.d.ts` that zoni did not
        /// write).
        #[arg(long)]
        target: Option<String>,
        /// With zoni.toml: build only the `[[build]]` with this name.
        #[arg(long)]
        name: Option<String>,
        /// With zoni.toml: let flags drop a guarantee the file requests
        /// (`--no-strict`, or a `--backend` other than `rattle` for
        /// `proved = true`). Each one dropped is reported.
        #[arg(long)]
        allow_weaker: bool,
    },
    /// Prove contracts and trap freedom with Z3 (`$ZONI_Z3` or `z3` on PATH).
    ///
    /// Counterexamples are replayed in the reference interpreter: a refuted
    /// obligation comes with concrete arguments that make the code fail.
    Prove {
        file: PathBuf,
        /// Only this function.
        #[arg(long)]
        function: Option<String>,
        #[arg(long)]
        json: bool,
        /// Append the SMT-LIB queries to this file.
        #[arg(long)]
        smt: Option<PathBuf>,
        /// Solver timeout per obligation, in milliseconds.
        #[arg(long, default_value_t = 10000)]
        timeout: u32,
        /// Prove the code after number lowering, with the loop invariants
        /// lowering inferred (what the native backends compile).
        #[arg(long)]
        lowered: bool,
    },
    /// A TypeScript compatibility scoreboard: check every function-like
    /// declaration as if it began with "use native" (files are not changed),
    /// and rank what blocks them.
    ///
    /// Paths are files or directories (searched for .ts, .tsx, .mts and .cts
    /// files). Each path is reported as its own root. Unless included with a
    /// flag, node_modules, declaration files (.d.ts), tests and test fixtures
    /// (*.test.ts, *.spec.ts, and directories such as test, tests,
    /// __tests__, fixtures) are skipped, as are dist and coverage.
    Analyze {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
        /// List every function with its stage and blockers (text output).
        #[arg(long)]
        functions: bool,
        /// Also build the compiled functions with the C backend.
        #[arg(long)]
        build: bool,
        /// C compiler for `--build`.
        #[arg(long, default_value = "clang")]
        cc: String,
        /// Also prove the compiled functions with Z3 (`$ZONI_Z3` or `z3` on PATH).
        #[arg(long)]
        prove: bool,
        /// Solver timeout per obligation for `--prove`, in milliseconds.
        #[arg(long, default_value_t = 5000)]
        timeout: u32,
        #[arg(long)]
        include_tests: bool,
        #[arg(long)]
        include_node_modules: bool,
        #[arg(long)]
        include_dts: bool,
    },
    /// Challenge the specifications: plant deliberate mistakes (mutants) in
    /// each function that has a contract or a declared budget, and report
    /// which ones every proof obligation of the original contract still
    /// accepts (needs z3).
    ///
    /// A mutant is killed when `zoni prove` (or a `zoni verify` budget)
    /// rejects it. One that is still proved and behaves differently from the
    /// original on some input is a specification gap. One that no generated
    /// input tells apart is reported as possibly equivalent. Exits 1 when a
    /// mutant survives.
    Challenge {
        file: PathBuf,
        /// Only this function.
        #[arg(long)]
        function: Option<String>,
        #[arg(long)]
        json: bool,
        /// At most this many mutants per function (chosen round-robin over
        /// the mutant families, deterministically).
        #[arg(long, default_value_t = 100)]
        max_mutants: usize,
        /// Inputs per function for telling a surviving mutant from the original.
        #[arg(long, default_value_t = 400)]
        cases: usize,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Solver timeout per obligation, in milliseconds.
        #[arg(long, default_value_t = 10000)]
        timeout: u32,
    },
    /// Run a native function in the reference interpreter.
    ///
    /// Arguments: a number (`42`, `-1.5`, `NaN`), a boolean, or bytes as
    /// `hex:0001ff`, `@path` (file contents) or `-` (stdin).
    Run {
        file: PathBuf,
        /// Check `requires`, `ensures` and loop invariants while running.
        #[arg(long)]
        contracts: bool,
        /// Run the code after number lowering. With `--contracts`, this also
        /// checks the `requires` and loop invariants lowering stated.
        #[arg(long)]
        lowered: bool,
        function: String,
        args: Vec<String>,
    },
}

fn main() -> ExitCode {
    // The reference interpreter recurses on the host stack.
    let child = std::thread::Builder::new().stack_size(1 << 30).spawn(real_main).unwrap();
    child.join().unwrap_or(ExitCode::FAILURE)
}

fn real_main() -> ExitCode {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Check { file, json } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = frontend(&src);
            report(&src, &out.diagnostics, json);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            if !json {
                for f in &out.module.functions {
                    println!("native  {}", f.name);
                }
                for s in &out.skipped {
                    println!("skipped {s} (no \"use native\")");
                }
            }
            ExitCode::SUCCESS
        }
        Cmd::Core { file, lower } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = frontend(&src);
            report(&src, &out.diagnostics, false);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            let module = if lower {
                let (m, rep) = zoni_codegen::numbers::lower_numbers(&out.module);
                let diags = zoni_core::check::check_module(&m);
                report(&src, &diags, false);
                for f in &rep.functions {
                    println!(
                        "// {}: {} bounds proved, {} checked at run time, return range {:?}, retyped {:?}",
                        f.name,
                        f.bounds_proved,
                        f.bounds_checked,
                        f.return_range.map(|r| (r.lo, r.hi)),
                        f.retyped_locals.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>()
                    );
                }
                m
            } else {
                out.module
            };
            print!("{}", zoni_core::print::module_to_string(&module));
            ExitCode::SUCCESS
        }
        Cmd::Verify { file, json, save } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = frontend(&src);
            report(&src, &out.diagnostics, json);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            let VerifyOut { ev, diags, .. } = verify_module(&src, &out.module, prove_options_interactive());
            report(&src, &diags, json);
            if json {
                println!("{}", zoni_verify::report::to_json(&ev));
            } else {
                print!("{}", zoni_verify::report::render(&ev));
            }
            let violated = ev.iter().any(|f| f.claims.iter().any(|c| c.status == zoni_verify::report::Status::Violated));
            if let Some(path) = save {
                let fps = zoni_verify::evidence::fingerprints(&out.module);
                let claims: serde_json::Value = serde_json::from_str(&zoni_verify::report::to_json(&ev)).unwrap_or_default();
                let fns: Vec<serde_json::Value> = fps
                    .iter()
                    .map(|fp| {
                        let c = claims.as_array().and_then(|a| a.iter().find(|x| x["function"] == fp.name.as_str())).map(|x| x["claims"].clone()).unwrap_or_default();
                        serde_json::json!({"function": fp.name, "own": fp.own, "deep": fp.deep, "deps": fp.deps, "claims": c})
                    })
                    .collect();
                let doc = serde_json::json!({"zoni_evidence": 1, "file": file.display().to_string(), "functions": fns});
                if let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()) {
                    eprintln!("error: cannot write {}: {e}", path.display());
                    return ExitCode::from(2);
                }
                eprintln!("saved evidence for {} functions to {}", fps.len(), path.display());
            }
            if violated || diags.iter().any(|d| d.is_error()) { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Cmd::Build { file, output, no_lower, emit_c, cc, opt, backend, proved, no_trap_proofs, strict, no_strict, evidence, target, name, allow_weaker } => {
            let flags = project::Flags { output, target, backend, cc, opt, strict, no_strict, proved, no_trap_proofs, evidence, allow_weaker };
            match file {
                Some(file) => {
                    for (on, flag) in [(name.is_some(), "--name"), (no_strict, "--no-strict"), (allow_weaker, "--allow-weaker")] {
                        if on {
                            eprintln!("error: {flag} applies to builds from zoni.toml, so it cannot be given with FILE");
                            return ExitCode::from(2);
                        }
                    }
                    warn_ignored_project(&file, strict, proved);
                    let target = flags.target.unwrap_or_else(|| "exe".into());
                    let output = flags.output.unwrap_or_else(|| if target == "node" { file.with_extension("node") } else { file.with_extension("") });
                    let job = BuildJob {
                        file,
                        output,
                        lower: !no_lower,
                        emit_c,
                        cc: flags.cc.unwrap_or_else(|| "clang".into()),
                        opt: flags.opt.unwrap_or_else(|| "-O2".into()),
                        backend: flags.backend.unwrap_or_else(|| "c".into()),
                        proved,
                        trap_proofs: !no_trap_proofs,
                        strict,
                        evidence: flags.evidence,
                        target,
                    };
                    build_one(&job)
                }
                None => build_project(name.as_deref(), &flags, !no_lower, emit_c),
            }
        }
        Cmd::Diff { file, cases, seed, no_node, native, rust, rattle, rattle_proved, addon, addon_bun } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = frontend(&src);
            report(&src, &out.diagnostics, false);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            let (lowered, _) = zoni_codegen::numbers::lower_numbers(&out.module);
            let ld = zoni_core::check::check_module(&lowered);
            if !ld.is_empty() {
                report(&src, &ld, false);
                return ExitCode::FAILURE;
            }
            let cs = diff::generate_cases(&out.module, &src, cases, seed);
            if let Err(e) = diff::check_cases(&out.module, &cs) {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
            let mut engines: Vec<Box<dyn diff::Engine>> = vec![];
            if !no_node && !src.name.ends_with(".zn") {
                engines.push(Box::new(diff::node_engine(&file)));
            }
            engines.push(Box::new(diff::Interp { label: "core", module: &out.module }));
            engines.push(Box::new(diff::Interp { label: "lowered", module: &lowered }));
            let tmp = std::env::temp_dir().join(format!("zoni-diff-{}", std::process::id()));
            // Removed on every return, so repeated runs (fuzzing) do not
            // fill the temporary directory with executables.
            let _cleanup = RemoveOnDrop(tmp.clone());
            if native {
                let exe = tmp.join("native");
                let _ = std::fs::create_dir_all(&tmp);
                if let Err(e) = build_native(&src, true, &exe, false, "clang", "-O2", true, &mut vec![]) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                engines.push(Box::new(diff::Process { label: "native".into(), program: exe, args: vec![] }));
            }
            if addon || addon_bun {
                let lib = tmp.join("addon.node");
                let _ = std::fs::create_dir_all(&tmp);
                if let Err(e) = build_addon(&src, true, &lib, false, "clang", "-O2", true, &mut vec![]) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                for (on, host) in [(addon, "node"), (addon_bun, "bun")] {
                    if on {
                        engines.push(Box::new(diff::addon_engine(host, &lib, &lib.with_extension("d.ts"))));
                    }
                }
            }
            if rust {
                let exe = tmp.join("rust");
                let _ = std::fs::create_dir_all(&tmp);
                if let Err(e) = build_rust(&src, true, &exe, false, &mut vec![]) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                engines.push(Box::new(diff::Process { label: "rust".into(), program: exe, args: vec![] }));
            }
            if rattle {
                let exe = tmp.join("rattle");
                let _ = std::fs::create_dir_all(&tmp);
                if let Err(e) = build_rattle(&src, &exe) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                engines.push(Box::new(diff::Process { label: "rattle".into(), program: exe, args: vec![] }));
            }
            if rattle_proved {
                let exe = tmp.join("proved");
                let _ = std::fs::create_dir_all(&tmp);
                if let Err(e) = build_rattle_proved(&src, true, &exe, true) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                engines.push(Box::new(diff::Process { label: "proved".into(), program: exe, args: vec![] }));
            }
            match diff::compare(&mut engines, &cs) {
                Ok(ms) => {
                    for m in &ms {
                        println!("MISMATCH {}", m.case.line().replace('\t', " "));
                        for (n, o) in &m.outputs {
                            println!("    {n:>8}: {o}");
                        }
                    }
                    let names: Vec<String> = engines.iter().map(|e| e.name()).collect();
                    println!("{} cases, {} mismatches across {}", cs.len(), ms.len(), names.join(", "));
                    if ms.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Evidence { evidence, file } => {
            let text = match std::fs::read_to_string(&evidence) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: cannot read {}: {e}", evidence.display());
                    return ExitCode::from(2);
                }
            };
            let doc: serde_json::Value = match serde_json::from_str(&text) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("error: {} is not an evidence file: {e}", evidence.display());
                    return ExitCode::from(2);
                }
            };
            let file = file.unwrap_or_else(|| PathBuf::from(doc["file"].as_str().unwrap_or("")));
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = frontend(&src);
            if out.has_errors() {
                report(&src, &out.diagnostics, false);
                println!("all evidence for {} is stale: the file no longer compiles", file.display());
                return ExitCode::FAILURE;
            }
            let saved: Vec<(String, String, String)> = doc["functions"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|f| (f["function"].as_str().unwrap_or("").to_string(), f["own"].as_str().unwrap_or("").to_string(), f["deep"].as_str().unwrap_or("").to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let mut stale = 0;
            for (name, st) in zoni_verify::evidence::freshness(&saved, &out.module) {
                use zoni_verify::evidence::Freshness;
                let what = match &st {
                    Freshness::Current => "current".to_string(),
                    Freshness::Changed => format!("STALE    `{name}` changed since the evidence was produced"),
                    Freshness::CalleeChanged(cs) => format!("STALE    callee {} changed", cs.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")),
                    Freshness::Removed => format!("STALE    `{name}` no longer exists"),
                };
                if st != Freshness::Current {
                    stale += 1;
                }
                println!("  {name:<24} {what}");
            }
            if stale > 0 {
                println!("{stale} of {} functions have stale evidence; rerun `zoni verify --save`", saved.len());
                ExitCode::FAILURE
            } else {
                println!("all evidence is current");
                ExitCode::SUCCESS
            }
        }
        Cmd::Prove { file, function, json, smt, timeout, lowered } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let mut out = frontend(&src);
            report(&src, &out.diagnostics, json);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            if lowered {
                out.module = zoni_codegen::numbers::lower_numbers(&out.module).0;
            }
            let Some(z3) = zoni_prove::z3::find() else {
                eprintln!("error: z3 not found; install it or set ZONI_Z3 to its path");
                return ExitCode::from(2);
            };
            if let Some(p) = &smt {
                let _ = std::fs::remove_file(p);
            }
            let opts = zoni_prove::Options { z3, timeout_ms: timeout, inline_depth: 4, dump: smt, stop_at_failure: false, rlimit: 0, early_exit: None, retry_as_doubles: lowered };
            let mut ok = true;
            for (i, f) in out.module.functions.iter().enumerate() {
                if function.as_ref().is_some_and(|n| n != &f.name) {
                    continue;
                }
                let p = zoni_prove::prove_function(&out.module, i as u32, &opts);
                ok &= p.all_proved() || (p.unsupported.is_none() && p.obligations.is_empty() && !p.vacuous);
                if json {
                    println!("{}", prove_json(&src, &p));
                } else {
                    print!("{}", prove_text(&src, &p));
                }
            }
            if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        Cmd::Analyze { paths, json, functions, build, cc, prove, timeout, include_tests, include_node_modules, include_dts } => {
            analyze::run(analyze::Options { paths, json, functions, build, cc, prove, timeout, include_tests, include_node_modules, include_dts })
        }
        Cmd::Challenge { file, function, json, max_mutants, cases, seed, timeout } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = frontend(&src);
            report(&src, &out.diagnostics, json);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            let Some(z3) = zoni_prove::z3::find() else {
                eprintln!("error: z3 not found; install it or set ZONI_Z3 to its path");
                return ExitCode::from(2);
            };
            if let Some(n) = &function {
                if out.module.function(n).is_none() {
                    eprintln!("error: no native function named `{n}`");
                    return ExitCode::from(2);
                }
            }
            let opts = challenge::Options { z3, timeout_ms: timeout, max_mutants, cases, seed, function };
            let reports = challenge::challenge(&src, &out.module, &opts);
            if json {
                println!("{}", challenge::to_json(&src.name, &reports));
            } else {
                print!("{}", challenge::render(&reports));
            }
            if reports.iter().any(|r| r.survived() > 0) { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Cmd::Run { file, contracts, lowered, function, args } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let mut out = frontend(&src);
            report(&src, &out.diagnostics, false);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            if lowered {
                out.module = zoni_codegen::numbers::lower_numbers(&out.module).0;
            }
            let Some((_, f)) = out.module.function(&function) else {
                eprintln!("error: no native function named `{function}`");
                return ExitCode::from(2);
            };
            let tys = f.param_tys();
            if tys.len() != args.len() {
                eprintln!("error: `{function}` takes {} arguments, got {}", tys.len(), args.len());
                return ExitCode::from(2);
            }
            let mut vals = vec![];
            for (t, a) in tys.iter().zip(&args) {
                match parse_arg(t, a) {
                    Ok(v) => vals.push(v),
                    Err(e) => {
                        eprintln!("error: {e}");
                        return ExitCode::from(2);
                    }
                }
            }
            let mut it = Interpreter::new(&out.module);
            it.check_contracts = contracts;
            let before = zoni_interp::fresh_copies(&vals);
            match it.call_by_name(&function, vals.clone()) {
                Ok(v) => {
                    println!("{}{}", zoni_interp::display_js(&v), zoni_interp::display_writes(&before, &vals));
                    ExitCode::SUCCESS
                }
                Err(t) => {
                    let (l, c) = src.line_col(t.span.lo);
                    eprintln!("trap: {} in `{}` at {}:{l}:{c}", t.kind.describe(), t.function, src.name);
                    ExitCode::from(3)
                }
            }
        }
    }
}

/// One build's settings, from the command line or from zoni.toml.
struct BuildJob {
    file: PathBuf,
    output: PathBuf,
    lower: bool,
    emit_c: bool,
    cc: String,
    opt: String,
    backend: String,
    proved: bool,
    trap_proofs: bool,
    strict: bool,
    evidence: Option<PathBuf>,
    target: String,
}

/// `zoni build FILE` does not read zoni.toml. If the nearest one builds
/// FILE with a guarantee this command line does not ask for, say so.
fn warn_ignored_project(file: &std::path::Path, strict: bool, proved: bool) {
    let Ok(Some(path)) = project::find(std::path::Path::new(".")) else { return };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(entries) = project::parse(&text, &path) else { return };
    for e in entries.iter().filter(|e| paths::same_file(&e.source, file)) {
        let mut missing = vec![];
        if e.strict && !strict {
            missing.push("strict = true");
        }
        if e.proved && !proved {
            missing.push("proved = true");
        }
        if !missing.is_empty() {
            eprintln!(
                "warning: {} builds {} (`{}`) with {}, but `zoni build FILE` ignores {}; run `zoni build` (or `--name {}`) to use it",
                path.display(),
                file.display(),
                e.name(),
                missing.join(" and "),
                project::FILE_NAME,
                e.name()
            );
        }
    }
}

/// `zoni build` without FILE: every `[[build]]` of the nearest zoni.toml,
/// or the one `--name` selects, in order, stopping at the first failure.
fn build_project(name: Option<&str>, flags: &project::Flags, lower: bool, emit_c: bool) -> ExitCode {
    let path = match project::find(std::path::Path::new(".")) {
        Ok(Some(p)) => p,
        Ok(None) => {
            eprintln!("error: no FILE given, and no {} in this directory or a parent (up to the repository's root or $HOME)", project::FILE_NAME);
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    eprintln!("using {}", path.display());
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: cannot read {}: {e}", path.display());
            return ExitCode::from(2);
        }
    };
    let entries = match project::parse(&text, &path) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let selected: Vec<&project::Entry> = match name {
        Some(n) => match entries.iter().find(|e| e.name() == n) {
            Some(e) => vec![e],
            None => {
                let names: Vec<String> = entries.iter().map(|e| e.name()).collect();
                eprintln!("error: {} has no build named `{n}` (it has {})", path.display(), names.join(", "));
                return ExitCode::from(2);
            }
        },
        None => entries.iter().collect(),
    };
    if selected.len() > 1 {
        for (given, flag) in [(flags.output.is_some(), "-o"), (flags.evidence.is_some(), "--evidence")] {
            if given {
                eprintln!("error: {flag} names one file, but {} has {} builds; select one with --name", path.display(), selected.len());
                return ExitCode::from(2);
            }
        }
    }
    // Every build is resolved first, so a flag that would weaken any of
    // them fails before anything is built.
    let mut jobs = vec![];
    for e in &selected {
        let r = match project::resolve(e, flags) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("{err}");
                return ExitCode::from(2);
            }
        };
        for w in &r.weakened {
            eprintln!("warning: building `{}` without the {w} that {} asks for (--allow-weaker)", e.name(), path.display());
        }
        jobs.push((e.name(), r));
    }
    let jobs: Vec<(String, BuildJob)> = jobs
        .into_iter()
        .map(|(name, r)| {
            let job = BuildJob {
                file: r.source,
                output: r.output,
                lower,
                emit_c,
                cc: r.cc,
                opt: r.opt,
                backend: r.backend,
                proved: r.proved,
                trap_proofs: r.trap_proofs,
                strict: r.strict,
                evidence: r.evidence,
                target: r.target,
            };
            (name, job)
        })
        .collect();
    // Before anything is built: every job's settings, and no file written by
    // one build is written by another or is any build's source.
    let mut writes: Vec<(String, PathBuf)> = vec![];
    for (name, job) in &jobs {
        if let Err(e) = check_job(job) {
            eprintln!("{e} (build `{name}`)");
            return ExitCode::from(2);
        }
        writes.extend(job_paths(job).into_iter().skip(1).map(|(what, p)| (format!("{what} of build `{name}`"), p)));
    }
    if let Some((a, b)) = paths::first_clash(&writes) {
        eprintln!("{}", clash_error(a, b));
        return ExitCode::from(2);
    }
    for (name, job) in &jobs {
        if let Some(w) = writes.iter().find(|w| paths::same_file(&w.1, &job.file)) {
            eprintln!("error: {} ({}) is the source of build `{name}`", w.0, w.1.display());
            return ExitCode::from(2);
        }
    }
    for (name, job) in jobs {
        let r = &job;
        for p in std::iter::once(&r.output).chain(r.evidence.as_ref()) {
            if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    eprintln!("error: cannot create {}: {e}", parent.display());
                    return ExitCode::from(2);
                }
            }
        }
        eprintln!("building `{name}` ({} → {})", r.file.display(), r.output.display());
        let code = build_one(&job);
        if code != ExitCode::SUCCESS {
            return code;
        }
    }
    ExitCode::SUCCESS
}

/// Optimization levels `--opt` accepts. Anything else could change what
/// the C means (`-Ofast` enables fast-math, which breaks JavaScript number
/// semantics; `-D`/`-U` could redefine the runtime's guards, such as
/// `ZN_MAX_DEPTH`). The C compiler itself (`--cc`) is trusted.
const OPT_LEVELS: [&str; 7] = ["-O0", "-O1", "-O2", "-O3", "-Os", "-Oz", "-Og"];

/// Check a job's settings that do not depend on the source.
fn check_job(job: &BuildJob) -> Result<(), String> {
    match (job.target.as_str(), job.backend.as_str()) {
        ("exe", "c" | "rust" | "rattle") => {}
        ("node", "c") => {}
        ("node", _) => return Err("error: `--target node` needs `--backend c`".into()),
        ("exe", other) => return Err(format!("error: unknown backend `{other}` (c, rust, rattle)")),
        (other, _) => return Err(format!("error: unknown target `{other}` (exe, node)")),
    }
    if job.proved && job.backend != "rattle" {
        return Err(format!("error: `--proved` needs `--backend rattle` (this build's backend is `{}`)", job.backend));
    }
    if job.proved && job.emit_c {
        return Err("error: `--emit-c` is not supported with `--backend rattle --proved` (the proved crate is in ~/.cache/zoni/rattle-proved/src/main.rt)".into());
    }
    if job.backend == "c" && !OPT_LEVELS.contains(&job.opt.as_str()) {
        return Err(format!("error: `--opt {}` is not one of {}", job.opt, OPT_LEVELS.join(", ")));
    }
    Ok(())
}

/// Every file a job writes, labelled, and its source. They must all be
/// different files.
fn job_paths(job: &BuildJob) -> Vec<(String, PathBuf)> {
    let mut v = vec![("the source".to_string(), job.file.clone()), ("the output".to_string(), job.output.clone())];
    if let Some(e) = &job.evidence {
        v.push(("the evidence".into(), e.clone()));
    }
    if job.target == "node" {
        v.push(("the declarations".into(), job.output.with_extension("d.ts")));
    }
    if let Some(e) = emitted_path(job) {
        v.push(("the emitted source".into(), e));
    }
    v
}

/// The source `--emit-c` writes next to the output, if any.
fn emitted_path(job: &BuildJob) -> Option<PathBuf> {
    let ext = match job.backend.as_str() {
        _ if !job.emit_c || job.proved => return None,
        "c" => "c",
        "rust" => "rs",
        "rattle" => "rt",
        _ => return None,
    };
    Some(job.output.with_extension(ext))
}

fn clash_error(a: &(String, PathBuf), b: &(String, PathBuf)) -> String {
    if a.1.display().to_string() == b.1.display().to_string() {
        format!("error: {} and {} are the same file ({})", a.0, b.0, a.1.display())
    } else {
        format!("error: {} ({}) and {} ({}) are the same file", a.0, a.1.display(), b.0, b.1.display())
    }
}

fn build_one(job: &BuildJob) -> ExitCode {
    if let Err(e) = check_job(job) {
        eprintln!("{e}");
        return ExitCode::from(2);
    }
    // No two of the source, the output, the evidence, the declarations and
    // the emitted source may be the same file: not by spelling, not through
    // a hard link or a symlink.
    if let Some((a, b)) = paths::first_clash(&job_paths(job)) {
        eprintln!("{}", clash_error(a, b));
        return ExitCode::from(2);
    }
    let BuildJob { file, output, lower, emit_c, cc, opt, backend, proved, trap_proofs, strict, evidence, target } = job;
    let (lower, emit_c, proved, strict) = (*lower, *emit_c, *proved, *strict);
    let (cc, opt, backend, target) = (cc.as_str(), opt.as_str(), backend.as_str(), target.as_str());
    let node = target == "node";
    let Some(src) = load(file) else { return ExitCode::from(2) };
    let trap_proofs = *trap_proofs && lower;
    let mut info = strict::Built::default();
    // Generated files this build wrote (declarations, emitted source).
    let mut written = vec![];
    let built = match backend {
        "c" if node => build_addon(&src, lower, output, emit_c, cc, opt, trap_proofs, &mut written).map(|t| info.trap_free = Some(t)),
        "c" => build_native(&src, lower, output, emit_c, cc, opt, trap_proofs, &mut written).map(|t| info.trap_free = Some(t)),
        "rust" => build_rust(&src, lower, output, emit_c, &mut written),
        "rattle" if proved => build_rattle_proved(&src, lower, output, false).map(|o| info.rattle = Some(o)),
        "rattle" => emit_rattle(&src, lower, output, emit_c, &mut written),
        other => Err(format!("error: unknown backend `{other}` (c, rust, rattle)")),
    };
    if let Err(e) = built {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    if strict || evidence.is_some() {
        let out = frontend(&src);
        // A Rattle-proved contract of a specialized function assumes
        // the parameter ranges lowering stated; Z3 must show every
        // call meets them before the contract counts (journal E31).
        if info.rattle.as_ref().is_some_and(|o| o.iter().any(|o| o.specialized > 0 && o.stated > 0)) {
            info.ranges = Some(ranges_established(&zoni_codegen::numbers::lower_numbers(&out.module).0));
        }
        let v = verify_module(&src, &out.module, prove_options_build());
        let settings = strict::Settings { backend, proved, lowered: lower, trap_proofs: trap_proofs && backend == "c", output, strict, cc, opt, target };
        let (mut doc, failures) = strict::assemble(&src, file, &out.module, &v, &info, &settings);
        // A failed strict build leaves nothing behind that could be
        // mistaken for its output: not the executable or addon, and none
        // of the generated files it wrote (declarations, emitted source).
        // Nothing it did not write is removed.
        let failed = strict && !failures.is_empty();
        let remove_outputs = || {
            let _ = std::fs::remove_file(output);
            for p in &written {
                let _ = std::fs::remove_file(p);
            }
        };
        if failed {
            remove_outputs();
            doc["output"]["removed"] = serde_json::json!(true);
        }
        if let Some(p) = &evidence {
            // Replaces the entry: never writes through a link to another file.
            if let Err(e) = paths::write_replacing(p, (serde_json::to_string_pretty(&doc).unwrap() + "\n").as_bytes()) {
                eprintln!("error: cannot write {}: {e}", p.display());
                if strict {
                    remove_outputs();
                }
                return ExitCode::from(2);
            }
            eprintln!("wrote the build's evidence to {}", p.display());
        }
        if failed {
            eprintln!("error: strict build failed: {} requested guarantee(s) not established", failures.len());
            for f in &failures {
                eprintln!("  {f}");
            }
            return ExitCode::FAILURE;
        }
        if strict {
            eprintln!("strict: every requested guarantee is established");
        }
    }
    eprintln!("built {}", output.display());
    ExitCode::SUCCESS
}

/// The first line of every C file zoni generates.
const C_HEADER: &str = "/* Generated by zoni from ";
/// The first line of every Rust or Rattle file zoni generates.
const RS_HEADER: &str = "// Generated by zoni from ";

/// `path` may be written: it does not exist, or it is a regular file (not
/// a symlink) that starts with `header`, so zoni wrote it. Anything else
/// may be the user's own file.
fn check_replaceable(path: &std::path::Path, header: &str) -> Result<(), String> {
    use std::io::Read;
    // Never through a symlink: its target may be anyone's file.
    if paths::is_symlink(path) {
        return Err(format!("error: {} is a symbolic link; zoni does not write through one (choose another output with -o)", path.display()));
    }
    let mut head = vec![0u8; header.len()];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head).map(|_| head)) {
        Ok(h) if h == header.as_bytes() => Ok(()),
        Ok(_) => Err(format!("error: {} exists and was not generated by zoni; not overwriting it (choose another output with -o)", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // Shorter than the header: not one of ours.
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(format!("error: {} exists and was not generated by zoni; not overwriting it (choose another output with -o)", path.display())),
        Err(e) => Err(format!("error: cannot read {}: {e}", path.display())),
    }
}

/// Write a generated file that `check_replaceable` accepted, replacing the
/// directory entry rather than writing through it, and record it as this
/// build's.
fn write_generated(path: &std::path::Path, bytes: &[u8], written: &mut Vec<PathBuf>) -> Result<(), String> {
    paths::write_replacing(path, bytes).map_err(|e| format!("error: cannot write {}: {e}", path.display()))?;
    written.push(path.to_path_buf());
    Ok(())
}

/// The file name of an intermediate in the scratch directory. It is the
/// same for every build: the C compiler records the source's file name in
/// the executable's symbol table and rustc records it in panic locations,
/// so a name taken from the output would make the bytes depend on it.
fn intermediate_name(ext: &str) -> PathBuf {
    PathBuf::from("zoni_native").with_extension(ext)
}

/// Deletes a directory when dropped.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// TypeScript -> Core -> (lowered) Core -> C -> executable.
/// Z3's resource budget per obligation when a build decides which checks to
/// omit.
const BUILD_RLIMIT: u64 = 10_000_000;

/// Z3's wall-clock limit per obligation there. The resource budget is meant
/// to decide, so that a busy machine proves the same functions as an idle
/// one; this only stops a query that ignores it. 30 seconds was too close:
/// floating-point queries passed it with a dozen solvers running (E35).
const BUILD_BACKSTOP_MS: u32 = 120_000;

/// Functions Z3 proves free of every trap the C backend checks for, in the
/// module the backend compiles. A function qualifies when every obligation
/// of its proof is proved (traps, loop invariants, its own `ensures`, and
/// the preconditions of what it calls), it has no `requires` (native entry
/// points do not check one, so the proof could not assume it), and every
/// callee contract the proof assumed belongs to a function that qualifies.
fn proved_trap_free(module: &zoni_core::Module) -> std::collections::BTreeSet<u32> {
    let mut out = std::collections::BTreeSet::new();
    let Some(z3) = zoni_prove::z3::find() else { return out };
    // The resource budget decides; the timeout is only a backstop well above
    // it, so a loaded machine proves the same functions as an idle one.
    let opts = zoni_prove::Options { z3, timeout_ms: BUILD_BACKSTOP_MS, inline_depth: 4, dump: None, stop_at_failure: true, rlimit: BUILD_RLIMIT, early_exit: None, retry_as_doubles: true };
    let proofs = zoni_prove::prove_module(module, &opts);
    if std::env::var_os("ZONI_DEBUG_TRAPS").is_some() {
        for (i, p) in proofs.iter().enumerate() {
            let bad: Vec<String> = p.obligations.iter().filter(|o| !matches!(o.status, zoni_prove::Status::Proved)).map(|o| format!("{:?}", o.kind)).collect();
            eprintln!("traps: `{}` all_proved={} unsupported={:?} assumed={:?} failing={bad:?}", module.functions[i].name, p.all_proved(), p.unsupported, p.assumed);
        }
    }
    // A proof under a `requires` covers only the calls that meet it. An
    // exported function can be called with anything, so it qualifies only
    // without one; an internal function only if every function that calls
    // it qualifies (each proved the `requires` at its calls).
    for (i, p) in proofs.iter().enumerate() {
        let f = &module.functions[i];
        if p.proved_except_termination() && (f.contract.requires.is_empty() || !f.exported) {
            out.insert(i as u32);
        }
    }
    let mut callers: Vec<std::collections::BTreeSet<u32>> = vec![Default::default(); module.functions.len()];
    for (i, f) in module.functions.iter().enumerate() {
        zoni_core::ir::walk_block_exprs(&f.body, &mut |e| {
            if let zoni_core::ir::ExprKind::Call(g, _) = &e.kind {
                callers[*g as usize].insert(i as u32);
            }
        });
    }
    // Drop functions whose proof assumed an unqualified callee's contract,
    // and functions with a `requires` called from an unqualified caller,
    // until nothing changes.
    loop {
        let before = out.len();
        let names: std::collections::BTreeSet<&str> = out.iter().map(|&i| module.functions[i as usize].name.as_str()).collect();
        let snapshot = out.clone();
        out.retain(|&i| {
            let f = &module.functions[i as usize];
            proofs[i as usize].assumed.iter().all(|g| names.contains(g.as_str())) && (f.contract.requires.is_empty() || callers[i as usize].iter().all(|c| snapshot.contains(c)))
        });
        if out.len() == before {
            break;
        }
    }
    out
}

/// For each function of the lowered module with parameter ranges stated by
/// number lowering (`Contract::specialized`): whether Z3 proves that every
/// call in the module meets its `requires`, or why not.
///
/// A caller's proof of the callee's `requires` holds for every run of that
/// caller in which the caller's own proof assumptions hold: its `requires`,
/// its loop invariants and the callee contracts it assumed. So a caller
/// counts only when its contract obligations are all proved (invariants and
/// callee preconditions included) and every contract it assumed is
/// established (`strict::contracts_established`), and, if it has a
/// `requires` and is not exported, when every caller of it counts too
/// (greatest fixpoint). An exported function's `requires` is part of its
/// own stated contract. A function nobody calls meets its ranges vacuously.
fn ranges_established(m: &zoni_core::Module) -> std::collections::BTreeMap<String, Result<(), String>> {
    let mut out = std::collections::BTreeMap::new();
    let specialized: Vec<usize> = (0..m.functions.len()).filter(|&i| m.functions[i].contract.specialized > 0).collect();
    if specialized.is_empty() {
        return out;
    }
    let Some(z3) = zoni_prove::z3::find() else {
        for i in specialized {
            out.insert(m.functions[i].name.clone(), Err("Z3 is not available".to_string()));
        }
        return out;
    };
    let opts = zoni_prove::Options { z3, timeout_ms: BUILD_BACKSTOP_MS, inline_depth: 4, dump: None, stop_at_failure: true, rlimit: BUILD_RLIMIT, early_exit: None, retry_as_doubles: true };
    let proofs = zoni_prove::prove_module(m, &opts);
    let est = strict::contracts_established(m, &proofs);
    let mut callers: Vec<std::collections::BTreeSet<usize>> = vec![Default::default(); m.functions.len()];
    for (i, f) in m.functions.iter().enumerate() {
        zoni_core::ir::walk_block_exprs(&f.body, &mut |e| {
            if let zoni_core::ir::ExprKind::Call(g, _) = &e.kind {
                callers[*g as usize].insert(i);
            }
        });
    }
    let mut good: std::collections::BTreeSet<usize> = (0..m.functions.len()).filter(|&i| est[&m.functions[i].name]).collect();
    loop {
        let snapshot = good.clone();
        good.retain(|&i| {
            let f = &m.functions[i];
            f.exported || f.contract.requires.is_empty() || callers[i].iter().all(|c| snapshot.contains(c))
        });
        if good.len() == snapshot.len() {
            break;
        }
    }
    for i in specialized {
        let bad: Vec<&str> = callers[i].iter().filter(|c| !good.contains(c)).map(|&c| m.functions[c].name.as_str()).collect();
        let r = if bad.is_empty() { Ok(()) } else { Err(format!("Z3 does not establish them at the calls in `{}`", bad.join("`, `"))) };
        out.insert(m.functions[i].name.clone(), r);
    }
    out
}

/// Returns the functions (of the lowered module) compiled without the run-time
/// checks their trap proof covers.
fn build_native(src: &SourceFile, lower: bool, output: &std::path::Path, emit_c: bool, cc: &str, opt: &str, trap_proofs: bool, written: &mut Vec<PathBuf>) -> Result<Vec<String>, String> {
    let out = frontend(src);
    if out.has_errors() {
        let mut s = String::new();
        for d in &out.diagnostics {
            s.push_str(&d.render(src));
        }
        return Err(s);
    }
    let module = if lower { zoni_codegen::numbers::lower_numbers(&out.module).0 } else { out.module };
    let diags = zoni_core::check::check_module(&module);
    if !diags.is_empty() {
        return Err(diags.iter().map(|d| d.render(src)).collect());
    }
    let trap_free = if trap_proofs { proved_trap_free(&module) } else { Default::default() };
    for &i in &trap_free {
        eprintln!("`{}`: Z3 proved the lowered code free of traps; its run-time checks are omitted", module.functions[i as usize].name);
    }
    let c = zoni_backend_c::emit_with(&module, &trap_free).map_err(|e| format!("error: {}", e.0))?;
    let keep = emit_c.then(|| output.with_extension("c"));
    if let Some(k) = &keep {
        check_replaceable(k, C_HEADER)?;
    }
    let scratch = scratch::create()?;
    let c_path = scratch.path.join(intermediate_name("c"));
    std::fs::write(&c_path, &c).map_err(|e| format!("cannot write {}: {e}", c_path.display()))?;
    let status = std::process::Command::new(cc)
        .args([opt, "-std=gnu11", "-fwrapv", "-w", "-o"])
        .arg(output)
        .arg(&c_path)
        .arg("-lm")
        .status()
        .map_err(|e| format!("cannot run {cc}: {e}"))?;
    if let Some(k) = &keep {
        write_generated(k, c.as_bytes(), written)?;
    }
    if !status.success() {
        return Err(format!("{cc} failed with {status}"));
    }
    Ok(trap_free.iter().map(|&i| module.functions[i as usize].name.clone()).collect())
}

/// Like `build_native`, but a Node-API addon and its TypeScript declarations.
fn build_addon(src: &SourceFile, lower: bool, output: &std::path::Path, emit_c: bool, cc: &str, opt: &str, trap_proofs: bool, written: &mut Vec<PathBuf>) -> Result<Vec<String>, String> {
    let module = lowered_module(src, lower)?;
    let source = frontend(src).module;
    let trap_free = if trap_proofs { proved_trap_free(&module) } else { Default::default() };
    for &i in &trap_free {
        eprintln!("`{}`: Z3 proved the lowered code free of traps; its run-time checks are omitted", module.functions[i as usize].name);
    }
    let a = zoni_backend_c::emit_addon(&module, &source, &trap_free).map_err(|e| format!("error: {}", e.0))?;
    for (f, why) in &a.skipped {
        eprintln!("warning: `{f}` is not in the addon: {why}");
    }
    if a.exported.is_empty() {
        return Err("error: no exported function can cross the Node-API boundary".into());
    }
    // `foo.node` next to `foo.ts`: `foo.d.ts` may be the user's own.
    let dts = output.with_extension("d.ts");
    check_replaceable(&dts, zoni_backend_c::DTS_HEADER)?;
    // The C goes to a private directory: `foo.c` next to `foo.node` may be
    // the user's own too.
    let keep = emit_c.then(|| output.with_extension("c"));
    if let Some(k) = &keep {
        check_replaceable(k, C_HEADER)?;
    }
    let scratch = scratch::create()?;
    let c_path = scratch.path.join(intermediate_name("c"));
    std::fs::write(&c_path, &a.c).map_err(|e| format!("cannot write {}: {e}", c_path.display()))?;
    write_generated(&dts, a.dts.as_bytes(), written)?;
    let mut cmd = std::process::Command::new(cc);
    cmd.args([opt, "-std=gnu11", "-fwrapv", "-w", "-shared", "-fPIC", "-fvisibility=hidden", "-o"]).arg(output).arg(&c_path).arg("-lm");
    if cfg!(target_os = "macos") {
        // Node-API symbols resolve against the host process at load time.
        cmd.args(["-undefined", "dynamic_lookup"]);
    }
    let status = cmd.status().map_err(|e| format!("cannot run {cc}: {e}"))?;
    if let Some(k) = &keep {
        write_generated(k, a.c.as_bytes(), written)?;
    }
    if !status.success() {
        return Err(format!("{cc} failed with {status}"));
    }
    eprintln!("exports {}; declarations in {}", a.exported.join(", "), dts.display());
    Ok(trap_free.iter().map(|&i| module.functions[i as usize].name.clone()).collect())
}

fn lowered_module(src: &SourceFile, lower: bool) -> Result<zoni_core::Module, String> {
    let out = frontend(src);
    if out.has_errors() {
        return Err(out.diagnostics.iter().map(|d| d.render(src)).collect());
    }
    let module = if lower { zoni_codegen::numbers::lower_numbers(&out.module).0 } else { out.module };
    let diags = zoni_core::check::check_module(&module);
    if !diags.is_empty() {
        return Err(diags.iter().map(|d| d.render(src)).collect());
    }
    Ok(module)
}

/// Core -> Rattle's Rust dialect -> rustc. The same text is the Rattle
/// source, minus the dialect attribute.
fn build_rust(src: &SourceFile, lower: bool, output: &std::path::Path, keep: bool, written: &mut Vec<PathBuf>) -> Result<(), String> {
    let module = lowered_module(src, lower)?;
    let rs = zoni_backend_rattle::emit(&module, zoni_backend_rattle::Flavor::Rustc).map_err(|e| format!("error: {}", e.0))?;
    let kept = keep.then(|| output.with_extension("rs"));
    if let Some(k) = &kept {
        check_replaceable(k, RS_HEADER)?;
    }
    let scratch = scratch::create()?;
    let name = intermediate_name("rs");
    std::fs::write(scratch.path.join(&name), &rs).map_err(|e| format!("cannot write {}: {e}", scratch.path.join(&name).display()))?;
    // rustc runs in the scratch directory on a relative name, so the paths
    // it records (panic locations) do not depend on where that was.
    let abs_output = std::path::absolute(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let out = std::process::Command::new("rustc")
        .args(["--edition", "2021", "-O", "-C", "panic=abort", "--crate-name", "zoni_native", "-o"])
        .arg(&abs_output)
        .arg(&name)
        .current_dir(&scratch.path)
        .output()
        .map_err(|e| format!("cannot run rustc: {e}"))?;
    if let Some(k) = &kept {
        write_generated(k, rs.as_bytes(), written)?;
    }
    if !out.status.success() {
        return Err(format!("rustc failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(())
}

/// Core -> Rattle source -> Rattle at O3 (unproved). With `keep`, the
/// source is also written next to the output with the extension `.rt`.
fn emit_rattle(src: &SourceFile, lower: bool, output: &std::path::Path, keep: bool, written: &mut Vec<PathBuf>) -> Result<(), String> {
    let module = lowered_module(src, lower)?;
    let rt = zoni_backend_rattle::emit(&module, zoni_backend_rattle::Flavor::Rattle).map_err(|e| format!("error: {}", e.0))?;
    let kept = keep.then(|| output.with_extension("rt"));
    if let Some(k) = &kept {
        check_replaceable(k, RS_HEADER)?;
        write_generated(k, rt.as_bytes(), written)?;
        eprintln!("wrote {}", k.display());
    }
    rattle_compile(&rt, output)
}

/// The standard library crates, each with the crates it depends on.
const RATTLE_LIBS: [(&str, &[&str]); 7] = [
    ("core", &[]),
    ("os", &["core"]),
    ("access", &["core", "os"]),
    ("global", &["core"]),
    ("alloc", &["core", "global"]),
    ("heap", &["core", "access", "os"]),
    ("std", &["core", "access", "alloc", "global", "heap", "os"]),
];

/// Run one Rattle step.
fn rattle_step(compiler: &std::path::Path, step: &str, crate_name: &str, out: &std::path::Path, extra: &[std::ffi::OsString]) -> Result<(), String> {
    rattle_step_in(None, compiler, step, crate_name, out, extra)
}

/// `rattle_step`, run in `cwd` if given.
fn rattle_step_in(cwd: Option<&std::path::Path>, compiler: &std::path::Path, step: &str, crate_name: &str, out: &std::path::Path, extra: &[std::ffi::OsString]) -> Result<(), String> {
    let names: Vec<&str> = RATTLE_LIBS.iter().map(|l| l.0).collect();
    let mut cmd = std::process::Command::new(compiler);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let o = cmd
        .arg(step)
        .args(["--library-crates", &names.join(","), "--crate-name", crate_name, "--output"])
        .arg(out)
        .args(extra)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", compiler.display()))?;
    if !o.status.success() {
        return Err(format!("rattle {step} {crate_name} failed:\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)));
    }
    Ok(())
}

fn rattle_interfaces(lib: &std::path::Path, deps: &[&str]) -> Vec<std::ffi::OsString> {
    let mut v: Vec<std::ffi::OsString> = vec![];
    for d in deps {
        v.push("--interface".into());
        v.push(lib.join(format!("{d}.interface")).into());
        v.push("--codegen-interface".into());
        v.push(lib.join(format!("{d}.codegen-interface")).into());
    }
    v
}

/// The Rattle compiler in ZONI_RATTLE: the bootstrap's result, or its
/// stage 2 compiler while the later stages still check themselves.
fn rattle_compiler() -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let root = std::env::var_os("ZONI_RATTLE").map(std::path::PathBuf::from).ok_or("set ZONI_RATTLE to a bootstrapped Rattle checkout")?;
    let compiler = [root.join("build/rattle"), root.join("build/stage2/rattle")]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| format!("no Rattle compiler in {}/build; run its bootstrap.sh", root.display()))?;
    Ok((root, compiler))
}

/// The standard library compiled at O3 by this compiler, cached per
/// compiler under ~/.cache/zoni (about a minute the first time).
fn rattle_library(root: &std::path::Path, compiler: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let meta = std::fs::metadata(compiler).map_err(|e| e.to_string())?;
    let stamp = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let home = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")));
    let lib = home.ok_or("no HOME for the Rattle library cache")?.join(format!("zoni/rattle-{}-{stamp}", meta.len()));
    if lib.join("done").exists() {
        return Ok(lib);
    }
    eprintln!("building Rattle's standard library at O3 into {} (once per compiler)", lib.display());
    std::fs::create_dir_all(&lib).map_err(|e| e.to_string())?;
    for (name, deps) in RATTLE_LIBS {
        let src: std::ffi::OsString = root.join(format!("library/{name}/src/lib.rt")).into();
        let mut extra = rattle_interfaces(&lib, deps);
        extra.push(src);
        for step in ["interface", "codegen-interface", "bodies"] {
            rattle_step(compiler, step, name, &lib.join(format!("{name}.{step}")), &extra)?;
        }
        let mut bodies: Vec<std::ffi::OsString> = vec!["-O3".into(), lib.join(format!("{name}.bodies")).into()];
        bodies.extend(deps.iter().map(|d| lib.join(format!("{d}.bodies")).into()));
        rattle_step(compiler, "object", name, &lib.join(format!("{name}.object")), &bodies)?;
    }
    std::fs::write(lib.join("done"), "").map_err(|e| e.to_string())?;
    Ok(lib)
}

/// Compile Rattle source with Rattle at O3, with no proofs: Rattle's
/// `bodies`, `object -O3` and `link --unproved` steps, against a cached
/// standard library. ZONI_RATTLE names a bootstrapped Rattle checkout. The
/// source and every intermediate stay in a private directory, where the
/// steps run on relative names.
fn rattle_compile(rt: &str, output: &std::path::Path) -> Result<(), String> {
    let (root, compiler) = rattle_compiler()?;
    let lib = rattle_library(&root, &compiler)?;
    let names: Vec<&str> = RATTLE_LIBS.iter().map(|l| l.0).collect();
    let scratch = scratch::create()?;
    let dir = scratch.path.as_path();
    let rt_name = intermediate_name("rt");
    std::fs::write(dir.join(&rt_name), rt).map_err(|e| format!("cannot write {}: {e}", dir.join(&rt_name).display()))?;
    let (bodies, object, linked) = (std::path::Path::new("zoni_native.bodies"), std::path::Path::new("zoni_native.object"), std::path::Path::new("zoni_native.link"));
    let mut extra = rattle_interfaces(&lib, &names);
    extra.push(rt_name.into());
    let step = |step: &str, out: &std::path::Path, extra: &[std::ffi::OsString]| rattle_step_in(Some(dir), &compiler, step, "zoni_native", out, extra);
    step("bodies", bodies, &extra)?;
    let mut o: Vec<std::ffi::OsString> = vec!["-O3".into(), bodies.into()];
    o.extend(names.iter().map(|d| lib.join(format!("{d}.bodies")).into()));
    step("object", object, &o)?;
    let mut l: Vec<std::ffi::OsString> = vec!["--unproved".into()];
    l.extend(names.iter().map(|d| lib.join(format!("{d}.object")).into()));
    l.push(object.into());
    step("link", linked, &l)?;
    // Copied, not renamed: the scratch directory may be on another file system.
    let _ = std::fs::remove_file(output);
    std::fs::copy(dir.join(linked), output).map_err(|e| format!("cannot write {}: {e}", output.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(output, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())
}

/// A proved build: a Bazel module (cached under ~/.cache/zoni) with the
/// generated crate as a `rattle_binary`. Bazel proves the crate and the standard
/// library (cached after the first build) and compiles at O3.
/// What a proved Rattle build established about one function's contract.
pub(crate) struct RattleOutcome {
    /// The lowered function.
    pub name: String,
    /// Clauses stated to Rattle, and how many state a Core `ensures`.
    pub stated: usize,
    pub from_core: usize,
    /// Core `ensures` clauses with no Rattle translation, or no exact
    /// restatement after number lowering.
    pub untranslated: usize,
    pub unrestated: usize,
    /// Why nothing was stated, if so.
    pub why_none: Option<String>,
    /// The clauses assume this many parameter ranges that number lowering
    /// specialized the function to (`Contract::specialized`): they are about
    /// the module's own calls only.
    pub specialized: usize,
    /// Rattle proved every stated clause (else they were left out).
    pub proved: bool,
    pub rejected: bool,
    /// Left out after a build error that named no function (the build was
    /// retried first): not a verdict about this contract.
    pub unexplained: bool,
}

fn build_rattle_proved(src: &SourceFile, lower: bool, output: &std::path::Path, quiet: bool) -> Result<Vec<RattleOutcome>, String> {
    let module = lowered_module(src, lower)?;
    let root = std::env::var_os("ZONI_RATTLE").map(std::path::PathBuf::from).ok_or("set ZONI_RATTLE to a bootstrapped Rattle checkout")?;
    let root = std::fs::canonicalize(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !root.join("build/rattle").is_file() {
        return Err(format!("{}/build/rattle is missing: finish Rattle's bootstrap.sh first", root.display()));
    }
    // One module for every proved build, so Bazel proves the standard
    // library once and later builds only prove the program.
    let cache = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")));
    let dir = cache.ok_or("no HOME for the Rattle build cache")?.join("zoni/rattle-proved");
    let w = |name: &str, text: String| {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&p, text).map_err(|e| format!("cannot write {}: {e}", p.display()))
    };
    // Builds share the module, so one at a time: from writing the crate to
    // copying the executable, under an exclusive lock.
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let lock = std::fs::File::create(dir.join(".lock")).map_err(|e| format!("cannot create the build lock: {e}"))?;
    lock.lock().map_err(|e| format!("cannot take the build lock: {e}"))?;
    w("MODULE.bazel", format!("bazel_dep(name = \"rattle\")\nlocal_path_override(module_name = \"rattle\", path = {:?})\n", root.display().to_string()))?;
    w(".bazelversion", std::fs::read_to_string(root.join(".bazelversion")).unwrap_or_else(|_| "9.3.1\n".into()))?;
    w(".bazelrc", "build --incompatible_strict_action_env\nbuild --sandbox_default_allow_network=false\n".into())?;
    w(
        "BUILD.bazel",
        "load(\"@rattle//bazel:rules.bzl\", \"rattle_binary\")\n\n# Generated by zoni build --backend rattle --proved.\nrattle_binary(\n    name = \"prog\",\n    deps = [\"@rattle//library/std\"],\n    o3 = True,\n    const_eval = True,\n)\n".into(),
    )?;
    // Rattle's default tactic (proofs/Lib.antt, written below) tries every
    // goal that has no proof here.
    let bazel = std::env::var_os("ZONI_BAZEL").unwrap_or_else(|| "bazel".into());
    // Each function's Core contract goes in as `ensures`. A contract that
    // Rattle cannot prove (its tactic, not a counterexample) is left out and
    // the build retried, so the binary is always proved free of undefined
    // behavior and panics, and the report says which contracts carried over.
    let with_contract: Vec<&zoni_core::Function> =
        module.functions.iter().filter(|f| !zoni_backend_rattle::contract_clauses(&module, f).is_empty()).collect();
    let name_of = |f: &zoni_core::Function| zoni_backend_rattle::rattle_name(&module, &f.name);
    let mut skip = std::collections::BTreeSet::new();
    // Functions whose invariants broke the build: their contracts are
    // stated without them.
    let mut no_invariants = std::collections::BTreeSet::new();
    // Functions left out because Rattle rejected (not just failed to prove)
    // what was stated.
    let mut rejected = std::collections::BTreeSet::new();
    // Left out after an error that named no function, which may come from
    // Bazel or the machine rather than from the contracts.
    let mut unexplained = std::collections::BTreeSet::new();
    let mut retried = false;
    let (rt, invariants) = loop {
        let (rt, invariants) = zoni_backend_rattle::emit_proved(&module, &skip, &no_invariants).map_err(|e| format!("error: {}", e.0))?;
        // Bazel builds every source and proof file in the module, so only
        // these may be there.
        for sub in ["src", "proofs", "specs", "lemmas"] {
            remove_other_files(&dir.join(sub), &[dir.join("src/main.rt"), dir.join("proofs/Lib.antt"), dir.join("proofs/Invariants.antt")]);
        }
        w("proofs/Lib.antt", "pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic\n".into())?;
        w("src/main.rt", rt.clone())?;
        w("proofs/Invariants.antt", invariants.clone())?;
        let out = std::process::Command::new(&bazel)
            .args(["build", "//:prog", "--noshow_progress"])
            .current_dir(&dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|c| c.wait_with_output())
            .map_err(|e| format!("cannot run {}: {e}", bazel.to_string_lossy()))?;
        if out.status.success() {
            break (rt, invariants);
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if std::env::var_os("ZONI_RATTLE_DEBUG").is_some() {
            eprint!("{invariants}{err}");
        }
        let open: Vec<&&zoni_core::Function> = with_contract.iter().filter(|f| !skip.contains(&f.name)).collect();
        // Unproved goals leave out that function's contract.
        let unproved: Vec<String> = open.iter().filter(|f| err.contains(&format!("`{}` has goals", name_of(f)))).map(|f| f.name.clone()).collect();
        // Other errors are mapped to the function whose code or invariant
        // record they point into. Such a function is retried without its
        // invariants first, then without its contract.
        let mut blamed = std::collections::BTreeSet::new();
        for (file, text, head) in [("src/main.rt", &rt, "fn "), ("proofs/Invariants.antt", &invariants, "abbrev pub ")] {
            let marker = format!("--> {file}:");
            for (at, m) in err.match_indices(&marker) {
                let Some(line) = err[at + m.len()..].split(':').next().and_then(|l| l.parse::<usize>().ok()) else { continue };
                let owner = text.lines().take(line).collect::<Vec<_>>().into_iter().rev().find_map(|l| {
                    let rest = l.strip_prefix(head)?;
                    Some(rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next()?.to_string())
                });
                if let Some(f) = owner.and_then(|o| open.iter().find(|f| name_of(f) == o)) {
                    blamed.insert(f.name.clone());
                }
            }
        }
        let mut progress = !unproved.is_empty();
        skip.extend(unproved);
        for f in blamed {
            if skip.contains(&f) {
                continue;
            }
            progress = true;
            let has_record = invariants.contains(&format!("abbrev pub {} ", name_of(module.functions.iter().find(|g| g.name == f).unwrap())));
            if has_record && no_invariants.insert(f.clone()) {
                continue;
            }
            rejected.insert(f.clone());
            skip.insert(f);
        }
        if progress {
            // A new build: a later unexplained error gets its own retry.
            retried = false;
        }
        if !progress {
            // An error that points nowhere useful may be transient (a busy
            // machine, the Bazel server): build the same thing once more
            // before giving anything up.
            if !retried {
                retried = true;
                continue;
            }
            retried = false;
            // Still failing: build once more with no contracts at all, and
            // say so, with the error.
            let open: Vec<String> = open.iter().map(|f| f.name.clone()).collect();
            if open.is_empty() {
                eprint!("{err}");
                return Err(format!("the proved Rattle build failed (see above; the crate is {})", dir.join("src/main.rt").display()));
            }
            eprintln!("warning: the proved Rattle build failed twice with an error that names no function; building without the contracts of {}:", open.join(", "));
            for l in err.lines().filter(|l| !l.trim().is_empty()).take(8) {
                eprintln!("  | {l}");
            }
            unexplained.extend(open.iter().cloned());
            skip.extend(open);
        }
    };
    // What Bazel proved is what this build wrote.
    for (name, text) in [("src/main.rt", &rt), ("proofs/Invariants.antt", &invariants)] {
        if std::fs::read_to_string(dir.join(name)).ok().as_deref() != Some(text.as_str()) {
            return Err(format!("{} changed during the build; build again", dir.join(name).display()));
        }
    }
    let mut outcomes = vec![];
    {
        for f in module.functions.iter().filter(|f| !f.contract.ensures.is_empty() || f.contract.unrestated > 0 || !zoni_backend_rattle::contract_clauses(&module, f).is_empty()) {
            let t = zoni_backend_rattle::contract(&module, f);
            outcomes.push(RattleOutcome {
                name: f.name.clone(),
                stated: t.clauses.len(),
                from_core: t.from_core,
                untranslated: t.untranslated,
                unrestated: t.unrestated,
                why_none: t.why_none.clone(),
                specialized: f.contract.specialized,
                proved: !t.clauses.is_empty() && !skip.contains(&f.name),
                rejected: rejected.contains(&f.name),
                unexplained: unexplained.contains(&f.name),
            });
            if quiet {
                continue;
            }
            if t.clauses.is_empty() {
                eprintln!("  `{}`: contract not stated to Rattle: {}", f.name, t.why_none.unwrap_or_default());
                continue;
            }
            let derived = t.clauses.len() - t.from_core;
            let what = match (t.from_core, derived) {
                (n, 0) => format!("{n} ensures clause(s)"),
                (0, _) => "`result == body`".to_string(),
                (n, _) => format!("{n} ensures clause(s) and `result == body`"),
            };
            let what = match t.from_core {
                n if n > 0 && f.contract.implied > 0 => format!("{what} ({} implied by the declaration)", f.contract.implied),
                _ => what,
            };
            let mut rest = String::new();
            if t.untranslated > 0 {
                rest += &format!("; {} clause(s) have no Rattle translation", t.untranslated);
            }
            if t.unrestated > 0 && f.contract.requires_unrestated {
                rest += &format!("; its {} clause(s) are left out, since a `requires` has no exact integer restatement after number lowering", t.unrestated);
            } else if t.unrestated > 0 {
                rest += &format!("; {} clause(s) have no exact integer restatement after number lowering", t.unrestated);
            }
            if f.contract.specialized > 0 {
                rest += "; only for the module's own calls: number lowering specialized its parameters to the integer ranges its callers pass, and the clauses assume them (not checked here; see `--evidence`)";
            }
            if skip.contains(&f.name) {
                let why = if unexplained.contains(&f.name) {
                    "the Rattle build failed with an error that names no function (see the warning)"
                } else if rejected.contains(&f.name) {
                    "Rattle rejected what was stated"
                } else {
                    "Rattle could not prove all of them"
                };
                eprintln!("  `{}`: {what} left out, since {why} (`zoni prove` checks the contract on Core){rest}", f.name);
            } else {
                eprintln!("  `{}`: Rattle proved {what} about the compiled code, for every call that returns{rest}", f.name);
            }
        }
    }
    let built = dir.join("bazel-bin/prog");
    let _ = std::fs::remove_file(output);
    std::fs::copy(&built, output).map_err(|e| format!("cannot copy {}: {e}", built.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(output, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    Ok(outcomes)
}

/// Delete every file under `dir` except `keep`.
fn remove_other_files(dir: &std::path::Path, keep: &[std::path::PathBuf]) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            remove_other_files(&p, keep);
        } else if !keep.contains(&p) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Build with Rattle (for `zoni diff`).
fn build_rattle(src: &SourceFile, output: &std::path::Path) -> Result<(), String> {
    emit_rattle(src, true, output, false, &mut vec![])
}

/// What `zoni verify` establishes about a module (also the basis of a
/// build's evidence).
pub(crate) struct VerifyOut {
    pub ev: Vec<zoni_verify::report::FunctionEvidence>,
    pub diags: Vec<zoni_core::Diagnostic>,
    /// The Core proofs (empty without Z3).
    pub proofs: Vec<zoni_prove::FnProof>,
}

/// Prover settings for `zoni verify` and `zoni prove`: a wall-clock limit.
fn prove_options_interactive() -> Option<zoni_prove::Options> {
    let z3 = zoni_prove::z3::find()?;
    Some(zoni_prove::Options { z3, timeout_ms: 10000, inline_depth: 4, dump: None, stop_at_failure: false, rlimit: 0, early_exit: None, retry_as_doubles: false })
}

/// Z3's resource budget per obligation when a strict build proves the
/// contracts (deterministic, so the same source gives the same verdict on
/// any machine load).
const STRICT_RLIMIT: u64 = 50_000_000;

/// Prover settings for builds that record evidence: a fixed resource
/// budget, with the timeout only as a backstop.
fn prove_options_build() -> Option<zoni_prove::Options> {
    let z3 = zoni_prove::z3::find()?;
    Some(zoni_prove::Options { z3, timeout_ms: 120_000, inline_depth: 4, dump: None, stop_at_failure: false, rlimit: STRICT_RLIMIT, early_exit: None, retry_as_doubles: false })
}

pub(crate) fn verify_module(src: &SourceFile, m: &zoni_core::Module, opts: Option<zoni_prove::Options>) -> VerifyOut {
    let fx = zoni_verify::effects::analyze(m);
    let mut diags = zoni_verify::effects::check(m, &fx, src);
    let (summaries, proof_diags, proofs) = match opts {
        Some(o) => prove_details(m, &o),
        None => (vec![], vec![], vec![]),
    };
    diags.extend(proof_diags);
    // Trap sites the solver proved unreachable discharge `panic` effect and
    // `panics never` violations.
    let safe: Vec<&str> = summaries.iter().filter(|p| p.no_traps == Some(true)).map(|p| p.name.as_str()).collect();
    diags.retain(|d| {
        let f = d.message.split('`').nth(1).unwrap_or("");
        let panic_claim = d.code == "ZV0103" || (d.code == "ZV0101" && d.message.contains("`panic`"));
        !(panic_claim && safe.contains(&f))
    });
    let violations: Vec<String> = diags
        .iter()
        .filter_map(|d| {
            let f = d.message.split('`').nth(1)?;
            let what = match d.code {
                "ZV0101" => "effects",
                "ZV0102" => "allocations",
                "ZV0103" => "panics",
                _ => return None,
            };
            Some(format!("{f}:{what}"))
        })
        .collect();
    let (_, lowering) = zoni_codegen::numbers::lower_numbers(m);
    let ev = zoni_verify::report::build_with(m, &fx, &lowering, &violations, &summaries);
    VerifyOut { ev, diags, proofs }
}

/// Run the prover and summarise per function, with its diagnostics.
fn prove_details(m: &zoni_core::Module, opts: &zoni_prove::Options) -> (Vec<zoni_verify::report::ProofSummary>, Vec<zoni_core::Diagnostic>, Vec<zoni_prove::FnProof>) {
    let proofs = zoni_prove::prove_module(m, opts);
    // No trap is reachable from `f` if its own obligations (including
    // inlined callees) are proved and every callee is trap-free too.
    // A proof assumes the contracts of the callees it does not inline, so
    // it only counts when those contracts are established; and no proof
    // covers the call-depth limit, which recursion can reach.
    let n = m.functions.len();
    let established = strict::contracts_established(m, &proofs);
    let depth = zoni_verify::effects::depth_can_trap(m);
    let mut safe: Vec<bool> = proofs
        .iter()
        .enumerate()
        .map(|(i, p)| p.traps_proved() && !p.vacuous && !depth[i] && p.assumed.iter().all(|g| established.get(g).copied().unwrap_or(false)))
        .collect();
    loop {
        let mut changed = false;
        for i in 0..n {
            if !safe[i] {
                continue;
            }
            let mut callees = vec![];
            zoni_core::ir::walk_block_exprs(&m.functions[i].body, &mut |e| {
                if let zoni_core::ExprKind::Call(g, _) = e.kind {
                    callees.push(g as usize);
                }
            });
            if callees.iter().any(|&g| !safe[g]) {
                safe[i] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut diags = vec![];
    for p in &proofs {
        use zoni_core::Diagnostic;
        if p.vacuous {
            diags.push(
                Diagnostic::error("ZP0003", p.span, format!("the preconditions of `{}` can never hold together", p.name))
                    .with_help("every proof about this function is vacuous; weaken or fix its `requires`"),
            );
        }
        for o in &p.obligations {
            match &o.status {
                zoni_prove::Status::Refuted { args, replay } => {
                    let mut d = Diagnostic::error("ZP0001", o.span, format!("`{}` can fail: {} is not guaranteed", p.name, o.kind.describe().trim_end_matches(" holds")))
                        .with_note(format!("counterexample: {}", args.join(", ")))
                        .with_note(format!("replayed in the interpreter: {replay}"));
                    if let Some(at) = replay.at {
                        let what = if replay.returned.is_some() { "the `return` that ran" } else { "where it failed" };
                        d = d.with_label(at, what);
                    }
                    diags.push(d.with_help("fix the code, or the contract if it states the wrong thing; `zoni prove` lists every obligation"));
                }
                zoni_prove::Status::Unproved { args, note } => diags.push(
                    Diagnostic::warning("ZP0002", o.span, format!("could not prove that {} in `{}`", o.kind.describe(), p.name))
                        .with_note(format!("solver model: {}", args.join(", ")))
                        .with_note(note.clone()),
                ),
                _ => {}
            }
        }
    }
    let sums = proofs
        .iter()
        .zip(safe)
        .map(|(p, safe)| {
            let contract: Vec<_> = p.obligations.iter().filter(|o| o.kind.is_contract()).collect();
            zoni_verify::report::ProofSummary {
                name: p.name.clone(),
                no_traps: if p.unsupported.is_some() { None } else { Some(safe) },
                contract_proved: contract.iter().filter(|o| o.status == zoni_prove::Status::Proved).count(),
                contract_total: contract.len(),
                contract_refuted: contract.iter().filter(|o| matches!(o.status, zoni_prove::Status::Refuted { .. })).count(),
                unsupported: p.unsupported.clone(),
                vacuous: p.vacuous,
            }
        })
        .collect();
    (sums, diags, proofs)
}

fn loc(src: &SourceFile, span: zoni_core::Span) -> String {
    let (l, c) = src.line_col(span.lo);
    format!("{}:{l}:{c}", src.name)
}

fn prove_text(src: &SourceFile, p: &zoni_prove::FnProof) -> String {
    use zoni_prove::Status;
    let mut s = format!("{}\n", p.name);
    if let Some(u) = &p.unsupported {
        s.push_str(&format!("  unsupported: {u}\n\n"));
        return s;
    }
    if p.vacuous {
        s.push_str("  VACUOUS  the preconditions are unsatisfiable, so every result below is meaningless\n");
    }
    for o in &p.obligations {
        let via = o.via.as_ref().map(|v| format!(" (inlined from `{v}`)")).unwrap_or_default();
        let (tag, extra) = match &o.status {
            // A clause proved only where it is defined: one of its
            // well-definedness obligations is not proved.
            Status::Proved if undefined_somewhere(p, o) => ("proved ", "\n           only where the clause is defined: a well-definedness obligation for it is not proved".to_string()),
            Status::Proved => ("proved ", String::new()),
            Status::Unknown if zoni_prove::opaque_kind(&o.kind) => ("UNKNOWN", " not encoded".to_string()),
            Status::Unknown => ("UNKNOWN", " solver gave up".to_string()),
            Status::Refuted { args, replay } => {
                let at = replay.at.map(|s| format!(" (line {})", src.line_col(s.lo).0)).unwrap_or_default();
                ("REFUTED", format!("\n           counterexample: ({})\n           replay: {replay}{at}", args.join(", ")))
            }
            Status::Unproved { args, note } => ("UNPROVED", format!("\n           model: ({})\n           {note}", args.join(", "))),
        };
        s.push_str(&format!("  {tag}  {:<44} {}{via}{extra}\n", o.kind.describe(), loc(src, o.span)));
        if !matches!(o.status, Status::Proved) {
            let text = src.snippet(o.span).lines().next().unwrap_or("").trim();
            if !text.is_empty() {
                s.push_str(&format!("           clause: {text}\n"));
            }
        }
    }
    let n = p.obligations.len();
    let k = p.obligations.iter().filter(|o| o.status == Status::Proved).count();
    s.push_str(&format!("  {k}/{n} obligations proved"));
    if p.doubles {
        s.push_str(", reading loop-carried numbers as unknown doubles");
    }
    if !p.assumed.is_empty() {
        s.push_str(&format!("; assumes the contracts of {}", p.assumed.iter().map(|a| format!("`{a}`")).collect::<Vec<_>>().join(", ")));
    }
    s.push_str("\n\n");
    s
}

/// Whether `o` (a clause) has a well-definedness obligation inside its
/// span that is not proved.
fn undefined_somewhere(p: &zoni_prove::FnProof, o: &zoni_prove::Obligation) -> bool {
    use zoni_prove::ObKind;
    matches!(o.kind, ObKind::Ensures(_) | ObKind::InvariantEntry | ObKind::InvariantPreserved)
        && p.obligations.iter().any(|w| {
            matches!(w.kind, ObKind::WellDefined(_)) && w.status != zoni_prove::Status::Proved && o.span.lo <= w.span.lo && w.span.hi <= o.span.hi
        })
}

fn prove_json(src: &SourceFile, p: &zoni_prove::FnProof) -> String {
    use zoni_core::diag::json_str;
    use zoni_prove::Status;
    let obs: Vec<String> = p
        .obligations
        .iter()
        .map(|o| {
            let (st, detail) = match &o.status {
                Status::Proved => ("proved", String::new()),
                Status::Unknown => ("unknown", String::new()),
                Status::Refuted { args, replay } => (
                    "refuted",
                    format!(",\"counterexample\":[{}],\"replay\":{}", args.iter().map(|a| json_str(a)).collect::<Vec<_>>().join(","), json_str(&replay.to_string())),
                ),
                Status::Unproved { args, note } => (
                    "unproved",
                    format!(",\"model\":[{}],\"note\":{}", args.iter().map(|a| json_str(a)).collect::<Vec<_>>().join(","), json_str(note)),
                ),
            };
            format!("{{\"obligation\":{},\"at\":{},\"status\":\"{st}\"{detail}}}", json_str(&o.kind.describe()), json_str(&loc(src, o.span)))
        })
        .collect();
    format!(
        "{{\"function\":{},\"unsupported\":{},\"vacuous\":{},\"doubles\":{},\"obligations\":[{}]}}",
        json_str(&p.name),
        p.unsupported.as_ref().map(|u| json_str(u)).unwrap_or("null".into()),
        p.vacuous,
        p.doubles,
        obs.join(",")
    )
}

/// Pick the frontend by file extension: `.zn` or TypeScript.
fn frontend(src: &SourceFile) -> zoni_ts::Lowered {
    if src.name.ends_with(".zn") {
        let out = zoni_zn::lower(src);
        zoni_ts::Lowered { module: out.module, diagnostics: out.diagnostics, skipped: vec![] }
    } else {
        zoni_ts::lower(src)
    }
}

fn load(path: &PathBuf) -> Option<SourceFile> {
    match std::fs::read_to_string(path) {
        Ok(t) => Some(SourceFile::new(path.display().to_string(), t)),
        Err(e) => {
            eprintln!("error: cannot read {}: {e}", path.display());
            None
        }
    }
}

fn report(src: &SourceFile, diags: &[zoni_core::Diagnostic], json: bool) {
    for d in diags {
        if json {
            println!("{}", d.to_json(src));
        } else {
            eprint!("{}", d.render(src));
        }
    }
}

pub fn parse_arg(t: &Ty, a: &str) -> Result<Value, String> {
    match t {
        Ty::F64 => parse_js_number(a).map(Value::F64).ok_or_else(|| format!("`{a}` is not a number")),
        Ty::Bool => match a {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(format!("`{a}` is not a boolean")),
        },
        Ty::Int(it) => match a.parse::<i128>() {
            Ok(v) if it.contains(v) => Ok(Value::Int(v)),
            _ => Err(format!("`{a}` is not a `{}`", it.name())),
        },
        Ty::Slice(e) if **e == Ty::Int(zoni_core::IntTy::U8) => {
            let bytes = if let Some(h) = a.strip_prefix("hex:") {
                decode_hex(h).ok_or_else(|| format!("`{a}` is not valid hex"))?
            } else if let Some(p) = a.strip_prefix('@') {
                std::fs::read(p).map_err(|e| format!("cannot read {p}: {e}"))?
            } else if a == "-" {
                use std::io::Read;
                let mut b = vec![];
                std::io::stdin().read_to_end(&mut b).map_err(|e| e.to_string())?;
                b
            } else {
                return Err(format!("bytes must be `hex:..`, `@file` or `-`, got `{a}`"));
            };
            Ok(Value::bytes(&bytes))
        }
        other => Err(format!("cannot pass an argument of type {other}")),
    }
}

pub fn decode_hex(h: &str) -> Option<Vec<u8>> {
    let h: String = h.chars().filter(|c| !c.is_whitespace() && *c != '_').collect();
    if h.len() % 2 != 0 {
        return None;
    }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok()).collect()
}

fn parse_js_number(a: &str) -> Option<f64> {
    match a {
        "NaN" => Some(f64::NAN),
        "Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        _ => a.parse::<f64>().ok().filter(|_| !a.contains(['i', 'n', 'I', 'N'])),
    }
}
