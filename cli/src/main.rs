use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod diff;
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
    },
    /// Check effect and resource budgets, and print the evidence report.
    Verify {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Compile the native functions to a standalone executable.
    ///
    /// The executable runs one call (`./out readLength hex:ffffffff`) or a
    /// batch of `function<TAB>args` lines from stdin. It contains no
    /// JavaScript engine.
    Build {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Skip proof-justified number lowering.
        #[arg(long)]
        no_lower: bool,
        /// Write the generated C next to the executable.
        #[arg(long)]
        emit_c: bool,
        /// C compiler to use.
        #[arg(long, default_value = "clang")]
        cc: String,
        #[arg(long, default_value = "-O2")]
        opt: String,
    },
    /// Run a native function in the reference interpreter.
    ///
    /// Arguments: a number (`42`, `-1.5`, `NaN`), a boolean, or bytes as
    /// `hex:0001ff`, `@path` (file contents) or `-` (stdin).
    Run {
        file: PathBuf,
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
            let out = zoni_ts::lower(&src);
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
            let out = zoni_ts::lower(&src);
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
        Cmd::Verify { file, json } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = zoni_ts::lower(&src);
            report(&src, &out.diagnostics, json);
            if out.has_errors() {
                return ExitCode::FAILURE;
            }
            let fx = zoni_verify::effects::analyze(&out.module);
            let diags = zoni_verify::effects::check(&out.module, &fx, &src);
            report(&src, &diags, json);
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
            let (_, lowering) = zoni_codegen::numbers::lower_numbers(&out.module);
            let ev = zoni_verify::report::build(&out.module, &fx, &lowering, &violations);
            if json {
                println!("{}", zoni_verify::report::to_json(&ev));
            } else {
                print!("{}", zoni_verify::report::render(&ev));
            }
            if diags.iter().any(|d| d.is_error()) { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Cmd::Build { file, output, no_lower, emit_c, cc, opt } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let output = output.unwrap_or_else(|| file.with_extension(""));
            match build_native(&src, !no_lower, &output, emit_c, &cc, &opt) {
                Ok(()) => {
                    eprintln!("built {}", output.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Diff { file, cases, seed, no_node, native } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = zoni_ts::lower(&src);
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
            let mut engines: Vec<Box<dyn diff::Engine>> = vec![];
            if !no_node {
                engines.push(Box::new(diff::node_engine(&file)));
            }
            engines.push(Box::new(diff::Interp { label: "core", module: &out.module }));
            engines.push(Box::new(diff::Interp { label: "lowered", module: &lowered }));
            let tmp = std::env::temp_dir().join(format!("zoni-diff-{}", std::process::id()));
            if native {
                let exe = tmp.join("native");
                let _ = std::fs::create_dir_all(&tmp);
                if let Err(e) = build_native(&src, true, &exe, false, "clang", "-O2") {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
                engines.push(Box::new(diff::Process { label: "native".into(), program: exe, args: vec![] }));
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
        Cmd::Run { file, function, args } => {
            let Some(src) = load(&file) else { return ExitCode::from(2) };
            let out = zoni_ts::lower(&src);
            report(&src, &out.diagnostics, false);
            if out.has_errors() {
                return ExitCode::FAILURE;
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
            match it.call_by_name(&function, vals) {
                Ok(v) => {
                    println!("{}", zoni_interp::display_js(&v));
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

/// TypeScript -> Core -> (lowered) Core -> C -> executable.
fn build_native(src: &SourceFile, lower: bool, output: &std::path::Path, emit_c: bool, cc: &str, opt: &str) -> Result<(), String> {
    let out = zoni_ts::lower(src);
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
    let c = zoni_backend_c::emit(&module).map_err(|e| format!("error: {}", e.0))?;
    let c_path = output.with_extension("c");
    std::fs::write(&c_path, &c).map_err(|e| format!("cannot write {}: {e}", c_path.display()))?;
    let status = std::process::Command::new(cc)
        .args([opt, "-std=gnu11", "-fwrapv", "-w", "-o"])
        .arg(output)
        .arg(&c_path)
        .arg("-lm")
        .status()
        .map_err(|e| format!("cannot run {cc}: {e}"))?;
    if !emit_c {
        let _ = std::fs::remove_file(&c_path);
    }
    if !status.success() {
        return Err(format!("{cc} failed with {status}"));
    }
    Ok(())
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

fn decode_hex(h: &str) -> Option<Vec<u8>> {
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
