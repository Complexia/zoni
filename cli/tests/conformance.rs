//! Runs `zoni diff` over every conformance program and example: Node (when
//! available), the reference interpreter, lowered Core and the native C
//! build must agree on every generated case.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn programs() -> Vec<PathBuf> {
    let mut out = vec![];
    for dir in ["tests/conformance", "examples/packet", "examples/http", "examples/http/tasks", "examples/ledger", "examples/ledger/mistakes", "examples/binary", "examples/json"] {
        for e in std::fs::read_dir(root().join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "ts" || x == "zn") {
                out.push(p);
            }
        }
    }
    // `tests/rattle/contracts.zn` takes options, which have no command-line form.
    out.push(root().join("tests/rattle/loops.zn"));
    out.push(root().join("tests/rattle/ts_contracts.ts"));
    out.sort();
    out
}

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("--version").output().is_ok_and(|o| o.status.success())
}

#[test]
fn every_engine_agrees() {
    let node = have("node");
    let clang = have("clang");
    let rustc = have("rustc");
    let mut failures = vec![];
    for p in programs() {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zoni"));
        cmd.arg("diff").arg(&p).args(["--cases", "150", "--seed", "5"]);
        if !node {
            cmd.arg("--no-node");
        }
        if clang {
            cmd.arg("--native");
            // The Node-API addon, loaded by each host that is installed.
            if node {
                cmd.arg("--addon");
            }
            if have("bun") {
                cmd.arg("--addon-bun");
            }
        }
        if rustc {
            cmd.arg("--rust");
        }
        // A bootstrapped Rattle checkout (see `zoni build --backend rattle`).
        if std::env::var_os("ZONI_RATTLE").is_some() {
            cmd.arg("--rattle");
            // Proved builds go through Bazel (ZONI_BAZEL).
            if std::env::var_os("ZONI_BAZEL").is_some() {
                cmd.arg("--rattle-proved");
            }
        }
        let out = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            // The status says whether it failed or was killed (a signal
            // leaves no output).
            failures.push(format!("{} ({}):\n{text}", p.display(), out.status));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn rejections_have_stable_codes() {
    let dir = root().join("tests/reject");
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "ts" && x != "zn") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        let want: Vec<&str> = text.lines().filter_map(|l| l.trim().strip_prefix("// expect: ")).collect();
        assert!(!want.is_empty(), "{} has no `// expect:` lines", p.display());
        let out = Command::new(env!("CARGO_BIN_EXE_zoni")).arg("check").arg("--json").arg(&p).output().unwrap();
        assert!(!out.status.success(), "{} was accepted", p.display());
        let got = String::from_utf8_lossy(&out.stdout);
        for w in want {
            assert!(got.contains(&format!("\"code\":\"{w}\"")), "{}: expected {w}, got:\n{got}", p.display());
        }
    }
}

/// `zoni diff` reports a `@case` it cannot run instead of panicking, and
/// skips exported functions whose parameters have no command-line form.
#[test]
fn diff_checks_cases() {
    let bin = env!("CARGO_BIN_EXE_zoni");
    let diff = |f: &str| Command::new(bin).args(["diff", "--no-node"]).arg(root().join(f)).output().unwrap();
    let out = diff("tests/diff/case_arity.ts");
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("`f` takes 2 arguments, but the case gives 1") && !text.contains("panicked"), "{text}");

    let out = diff("tests/diff/optional_case.ts");
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("cannot pass an argument of type Option<f64>") && !text.contains("panicked"), "{text}");

    let out = diff("tests/conformance/ts_optional_entry.ts");
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("warning[ZT0106]") && text.contains("0 mismatches"), "{text}");
    let check = Command::new(bin).args(["check", "--json"]).arg(root().join("tests/conformance/ts_optional_entry.ts")).output().unwrap();
    assert!(check.status.success());
    assert!(String::from_utf8_lossy(&check.stdout).contains("\"code\":\"ZT0106\""));
}

#[test]
fn hidden_allocation_is_caught() {
    let bin = env!("CARGO_BIN_EXE_zoni");
    let ok = |f: &str| Command::new(bin).arg("verify").arg(root().join(f)).output().unwrap();
    assert!(ok("examples/http/headers.ts").status.success());
    assert!(ok("examples/http/tasks/case-insensitive.ts").status.success());
    let bad = ok("examples/http/tasks/case-insensitive-attempt.ts");
    assert!(!bad.status.success());
    let text = String::from_utf8_lossy(&bad.stderr);
    assert!(text.contains("ZV0102"), "{text}");
    assert!(text.contains("calls `fieldMatches`"), "{text}");
    assert!(text.contains("buf.slice(at, at + name.length)"), "{text}");
}

fn z3() -> Option<String> {
    if let Ok(p) = std::env::var("ZONI_Z3") {
        return Some(p);
    }
    have("z3").then(|| "z3".to_string())
}

fn zoni(args: &[&str]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_zoni"));
    cmd.args(args).current_dir(root());
    if let Some(z) = z3() {
        cmd.env("ZONI_Z3", z);
    }
    let out = cmd.output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

/// The credit-transfer experiment: the correct version is proved, and each
/// planted mistake is caught with a stable code and, where the solver is
/// involved, a counterexample that reproduces in the interpreter.
#[test]
fn ledger_mistakes_are_caught() {
    if z3().is_none() {
        eprintln!("skipping: z3 not available (set ZONI_Z3)");
        return;
    }
    let (ok, text) = zoni(&["verify", "examples/ledger/transfer.zn"]);
    assert!(ok, "{text}");
    assert!(text.contains("SMT proof of every trap site"), "{text}");

    let (ok, text) = zoni(&["verify", "examples/ledger/mistakes/allocating-helper.zn"]);
    assert!(!ok);
    assert!(text.contains("ZV0102") && text.contains("calls `memo_ok`") && text.contains("memo.to_vec()"), "{text}");

    let (ok, text) = zoni(&["verify", "examples/ledger/mistakes/omitted-credit.zn"]);
    assert!(!ok);
    assert!(text.contains("ZP0001") && text.contains("ensures clause 2"), "{text}");
    assert!(text.contains("replayed in the interpreter: postcondition violated"), "{text}");

    let (ok, text) = zoni(&["verify", "examples/ledger/mistakes/rejects-all.zn"]);
    assert!(!ok);
    assert!(text.contains("ZP0001") && text.contains("ensures clause 1"), "{text}");
}

#[test]
fn zn_loop_proofs() {
    if z3().is_none() {
        eprintln!("skipping: z3 not available (set ZONI_Z3)");
        return;
    }
    let (_, text) = zoni(&["prove", "tests/conformance/zn_loops.zn"]);
    for f in ["fnv1a", "sum", "find", "isqrt", "clamp_add"] {
        let block = text.split("\n\n").find(|b| b.starts_with(f)).unwrap_or_else(|| panic!("no {f} in {text}"));
        assert!(!block.contains("UNPROVED") && !block.contains("REFUTED"), "{block}");
    }
    // Without an invariant the counter's bound is lost: reported as
    // unproved (the model does not reproduce), never as a bug.
    let block = text.split("\n\n").find(|b| b.starts_with("count_zeros")).unwrap();
    assert!(block.contains("UNPROVED") && !block.contains("REFUTED"), "{block}");
}

/// Saved evidence goes stale when the function or any callee changes, and
/// survives reformatting.
#[test]
fn evidence_goes_stale() {
    let dir = std::env::temp_dir().join(format!("zoni-evidence-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("t.zn");
    let ev = dir.join("e.json");
    let text = std::fs::read_to_string(root().join("examples/ledger/transfer.zn")).unwrap();
    std::fs::write(&src, &text).unwrap();
    let (ok, out) = zoni(&["verify", src.to_str().unwrap(), "--save", ev.to_str().unwrap()]);
    assert!(ok || z3().is_none(), "{out}");
    let (ok, out) = zoni(&["evidence", ev.to_str().unwrap()]);
    assert!(ok, "{out}");
    // Reformatting is not a change.
    std::fs::write(&src, text.replace("    if from.balance < amount {", "    if  from.balance<amount  {")).unwrap();
    let (ok, out) = zoni(&["evidence", ev.to_str().unwrap()]);
    assert!(ok, "{out}");
    // Changing a helper invalidates its callers.
    std::fs::write(&src, text.replace("    memo.len() <= MAX_MEMO\n", "    memo.len() < MAX_MEMO\n")).unwrap();
    let (ok, out) = zoni(&["evidence", ev.to_str().unwrap()]);
    assert!(!ok);
    assert!(out.contains("memo_ok") && out.contains("callee `memo_ok` changed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The C backend omits run-time checks only in functions Z3 proves
/// trap-free after number lowering, says which, and keeps every check with
/// `--no-trap-proofs` or where the proof fails.
#[test]
fn trap_proofs_omit_checks() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-trap-proofs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("sniff");
    let exe_s = exe.to_str().unwrap();
    // A call in an invariant to a function that never returns once made the
    // trap proof vacuous: the bounds check was omitted and the program
    // segfaulted (review 9). It must trap.
    let (ok, text) = zoni(&["build", "tests/soundness/contract_call_vacuity.zn", "-o", exe_s]);
    assert!(ok, "{text}");
    for f in ["spin", "spin2"] {
        assert!(!text.contains(&format!("`{f}`: Z3 proved")), "{text}");
        let out = Command::new(&exe).args([f, "5", "hex:00"]).output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{f}: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "trap: index out of bounds", "{f}");
    }
    // A negative wrapping shift amount in a clause is reduced modulo the
    // width, as the prover reduces it (review 10).
    let (ok, text) = zoni(&["run", "--contracts", "tests/soundness/contract_call_callees.zn", "wshl_neg", "1"]);
    assert!(ok && text.trim() == "1", "{text}");
    // A callee called from a clause runs with machine arithmetic (review 10).
    let (ok, text) = zoni(&["run", "--contracts", "tests/soundness/contract_call_callees.zn", "big_f", "255"]);
    assert!(!ok && text.contains("arithmetic overflow in `big`"), "{text}");
    let (ok, text) = zoni(&["build", "--emit-c", "examples/binary/sniff.ts", "-o", exe_s]);
    assert!(ok, "{text}");
    for f in ["looksBinary", "highShare"] {
        assert!(text.contains(&format!("`{f}`: Z3 proved the lowered code free of traps")), "{text}");
    }
    let c = std::fs::read_to_string(exe.with_extension("c")).unwrap();
    assert!(c.contains("Proved trap-free"), "no proved function in the C");
    let (ok, text) = zoni(&["build", "--emit-c", "--no-trap-proofs", "examples/binary/sniff.ts", "-o", exe_s]);
    assert!(ok && !text.contains("Z3 proved"), "{text}");
    let c = std::fs::read_to_string(exe.with_extension("c")).unwrap();
    assert!(!c.contains("Proved trap-free") && !c.contains("__builtin_unreachable()"), "checks omitted with --no-trap-proofs");
    // A reachable trap behind an inlined `while true` callee keeps its check.
    let (ok, text) = zoni(&["build", "tests/soundness/inline_loop_result.zn", "-o", exe_s]);
    assert!(ok, "{text}");
    assert!(!text.contains("`readSeven`: Z3 proved") && !text.contains("`readFar`: Z3 proved"), "{text}");
    let out = Command::new(&exe).args(["readSeven", "hex:01"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("trap"), "readSeven did not trap: {out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Guarded entries (journal E26): which functions get one, and what the
/// clones' `requires` lets Z3 prove.
#[test]
fn guarded_entries() {
    let (ok, core) = zoni(&["core", "--lower", "tests/conformance/ts_guarded.ts"]);
    assert!(ok, "{core}");
    for f in ["reciprocalSign", "sumBelow", "window", "square"] {
        assert!(core.contains(&format!("fn {f}.guarded(")), "no guarded clone of `{f}`:\n{core}");
    }
    // Its parameter takes fractions, so a clone would specialize nothing.
    assert!(!core.contains("fn halveSteps.guarded("), "{core}");
    // Recursion is reachable, so a guard would move the call depth trap.
    let (ok, core) = zoni(&["core", "--lower", "tests/conformance/zn_guard_depth.zn"]);
    assert!(ok && !core.contains(".guarded"), "{core}");
    if z3().is_none() {
        eprintln!("skipping the proofs: z3 not available (set ZONI_Z3)");
        return;
    }
    let (ok, core) = zoni(&["core", "--lower", "tests/conformance/ts_guard_contracts.ts"]);
    assert!(ok && core.contains("fn inc.guarded(") && !core.contains("okInt.guarded"), "{core}");
    let (ok, text) = zoni(&["prove", "--lowered", "tests/conformance/ts_guard_contracts.ts"]);
    assert!(ok, "{text}");
    let (ok, text) = zoni(&["build", "tests/conformance/ts_guard_contracts.ts", "-o", &std::env::temp_dir().join(format!("zoni-guard-{}", std::process::id())).to_string_lossy()]);
    assert!(ok, "{text}");
    for f in ["inc", "inc.guarded"] {
        assert!(text.contains(&format!("`{f}`: Z3 proved the lowered code free of traps")), "{text}");
    }
}

/// Regressions from the independent review of the prover: each file states,
/// per function, whether it must be proved, refuted (a counterexample that
/// reproduces) or left unproved. A wrong "proved" here is a soundness bug.
#[test]
fn soundness_regressions() {
    if z3().is_none() {
        eprintln!("skipping: z3 not available (set ZONI_Z3)");
        return;
    }
    let files: Vec<PathBuf> = std::fs::read_dir(root().join("tests/soundness")).unwrap().map(|e| e.unwrap().path()).collect();
    // Files are independent; the slow ones wait on solver timeouts.
    let counts: Vec<usize> = std::thread::scope(|sc| {
        let hs: Vec<_> = files.iter().map(|p| sc.spawn(move || check_soundness_file(p))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let checked: usize = counts.iter().sum();
    assert!(checked >= 15, "only {checked} expectations");
}

fn check_soundness_file(p: &Path) -> usize {
    let src = std::fs::read_to_string(p).unwrap();
    let rel = p.strip_prefix(root()).unwrap().to_str().unwrap().to_string();
    let (_, out) = zoni(&["prove", "--json", &rel]);
    let rows: Vec<serde_json::Value> = out.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let mut checked = 0;
    for line in src.lines().filter_map(|l| l.strip_prefix("// expect ")) {
        let (f, want) = line.split_once(": ").unwrap();
        let row = rows.iter().find(|r| r["function"] == f).unwrap_or_else(|| panic!("{rel}: no `{f}` in {out}"));
        let statuses: Vec<&str> = row["obligations"].as_array().unwrap().iter().map(|o| o["status"].as_str().unwrap()).collect();
        let ok = match want {
            "proved" => statuses.iter().all(|s| *s == "proved"),
            "refuted" => statuses.contains(&"refuted"),
            "unproved" => !statuses.iter().all(|s| *s == "proved") && !statuses.contains(&"refuted"),
            // Never proved; the solver may or may not find the counterexample.
            "not-proved" => !statuses.iter().all(|s| *s == "proved"),
            // Exactly this many refuted: the others are not blamed on the same input.
            w if w.starts_with("refuted ") => statuses.iter().filter(|s| **s == "refuted").count().to_string() == w["refuted ".len()..],
            w => panic!("{rel}: unknown expectation {w}"),
        };
        assert!(ok, "{rel}: `{f}` should be {want}, got {statuses:?}");
        checked += 1;
    }
    checked
}

/// Strict builds and build evidence (journal E27): every requested guarantee
/// must be established, each failure is named, and the executable is
/// removed when one is not.
#[test]
fn strict_builds() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-strict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("prog");
    let ev = dir.join("evidence.json");
    let (ok, text) = zoni(&["build", "--strict", "--evidence", ev.to_str().unwrap(), "tests/strict/passes.zn", "-o", exe.to_str().unwrap()]);
    assert!(ok && text.contains("strict: every requested guarantee is established") && exe.exists(), "{text}");
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ev).unwrap()).unwrap();
    assert_eq!(doc["established"], true);
    assert_eq!(doc["backend"], "c");
    assert_eq!(doc["source"]["sha256"].as_str().map(str::len), Some(64), "{doc}");
    assert_eq!(doc["output"]["sha256"].as_str().map(str::len), Some(64), "{doc}");
    let f = |name: &str| doc["functions"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap_or_else(|| panic!("no `{name}`")).clone();
    assert_eq!(f("clamp")["termination"]["status"], "proved");
    assert_eq!(f("sum_to")["termination"]["status"], "not established", "a loop without a measure: partial correctness only");
    for n in ["clamp", "sum_to"] {
        assert_eq!(f(n)["partial_correctness"]["status"], "proved", "{n}");
        assert_eq!(f(n)["compiled_code_contract"]["status"], "not proved", "the C backend is trusted, not proved: {n}");
    }
    // Every failure kind, each named; the executable is removed.
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/fails.zn", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    for want in [
        "`refuted`: contract refuted",
        "`vacuous`: contract vacuous",
        "`assumes`: contract unproved: assumes the contract of `refuted`",
        "`panics`: `panics never` is not established",
        "`allocates`: allocation budget 0 not established",
        "5 requested guarantee(s) not established",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    // Review regressions: recursion can reach the call-depth trap; a trap
    // proof resting on a refuted callee contract proves nothing; a loop
    // invariant is a stated guarantee.
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/review.zn", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    for want in [
        "`deep`: `panics never` is not established",
        "`even`: `panics never` is not established",
        "`small`: contract refuted",
        "`pick`: `panics never` is not established",
        "`count`: contract refuted: the loop invariant holds on entry",
        "5 requested guarantee(s) not established",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    // Termination (journal E29): proved measures pass; every way a stated
    // measure can fail to establish termination is named.
    let (ok, text) = zoni(&["build", "--strict", "--evidence", ev.to_str().unwrap(), "tests/strict/terminates.zn", "-o", exe.to_str().unwrap()]);
    assert!(ok, "{text}");
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ev).unwrap()).unwrap();
    for f in doc["functions"].as_array().unwrap() {
        assert_eq!(f["termination"]["status"], "proved", "{f}");
    }
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/terminates_fails.zn", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    for want in [
        "`spin`: termination not established: unproved: the loop's `decreases` measure",
        "`same`: termination not established: refuted: the recursive call makes `same`'s `decreases` measure smaller",
        "`skip`: termination not established: it relies on what is not established (refuted: the loop invariant is preserved)",
        "`uses_grow`: termination not established: it relies on the contract of `grow`, which is not established",
        "`ping`: termination not established: it can call `pong`, which is not shown to terminate",
        "7 requested guarantee(s) not established",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    // A contract made contradictory by rounding past the inlining depth
    // must not establish `panics never` for its caller (review 10).
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/clause_numbers.zn", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    assert!(text.contains("`g`: contract unproved") && text.contains("`f`: `panics never` is not established"), "{text}");
    // The review's regressions: a measure taken after a condition with side
    // effects, a callee `requires` violated two calls up, a measure calling
    // a function that never returns.
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/terminates_review.zn", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    for want in [
        "`cond`: termination not established: refuted",
        "`f`: precondition 1 of `h` is refuted",
        "`vac`: termination not established",
        "3 requested guarantee(s) not established",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    // A failed strict build leaves no executable, even when the evidence
    // cannot be written.
    let (ok, text) = zoni(&["build", "--strict", "--evidence", "/nonexistent/evidence.json", "tests/strict/fails.zn", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    // Without --strict the same file builds, and its evidence says what failed.
    let (ok, text) = zoni(&["build", "--evidence", ev.to_str().unwrap(), "tests/strict/fails.zn", "-o", exe.to_str().unwrap()]);
    assert!(ok && exe.exists(), "{text}");
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ev).unwrap()).unwrap();
    assert_eq!(doc["established"], false);
    assert_eq!(doc["not_established"].as_array().map(Vec::len), Some(5), "{doc}");
    // On the proved Rattle path, a contract that is not proved about the
    // compiled code fails a strict build (weakened, not retried away).
    if std::env::var_os("ZONI_RATTLE").is_some() && std::env::var_os("ZONI_BAZEL").is_some() {
        let (ok, text) = zoni(&["build", "--backend", "rattle", "--proved", "--strict", "--evidence", ev.to_str().unwrap(), "examples/ledger/transfer.zn", "-o", exe.to_str().unwrap()]);
        assert!(ok, "{text}");
        let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ev).unwrap()).unwrap();
        assert_eq!(doc["backend"], "rattle-proved");
        let t = doc["functions"].as_array().unwrap().iter().find(|f| f["name"] == "transfer").unwrap().clone();
        assert_eq!(t["compiled_code_contract"]["status"], "proved", "{t}");
        assert_eq!(t["memory_safety"]["status"], "proved", "{t}");
        let (ok, text) = zoni(&["build", "--backend", "rattle", "--proved", "--strict", "examples/ledger/mistakes/omitted-credit.zn", "-o", exe.to_str().unwrap()]);
        assert!(!ok && text.contains("`transfer`: contract") && !exe.exists(), "{text}");
        // Proved on Core, but clauses about byte contents have no Rattle
        // translation: weakened in the compiled code.
        let (ok, text) = zoni(&["build", "--backend", "rattle", "--proved", "--strict", "bench/http/headers.zn", "-o", exe.to_str().unwrap()]);
        assert!(!ok && text.contains("`next_line`: contract weakened in the compiled code") && !exe.exists(), "{text}");
        let (ok, text) = zoni(&["build", "--strict", "bench/http/headers.zn", "-o", exe.to_str().unwrap()]);
        assert!(ok, "the same contracts pass a strict C build, proved on Core: {text}");
        // Only `requires`: nothing to prove about the compiled code.
        let (ok, text) = zoni(&["build", "--backend", "rattle", "--proved", "--strict", "tests/strict/requires_only.zn", "-o", exe.to_str().unwrap()]);
        assert!(ok, "{text}");
    } else {
        eprintln!("skipping the Rattle part: needs ZONI_RATTLE and ZONI_BAZEL");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Node-API boundary (journal E28): argument checks, conversions, traps
/// as exceptions and per-thread state behave as `tests/addon/boundary.expected`
/// records, identically under Node and Bun; and the addon's own Node-API
/// declarations agree with the real header where one is installed.
#[test]
fn addon_boundary() {
    if !have("clang") || !have("node") {
        eprintln!("skipping: needs clang and node");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-addon-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("zn_boundary.node");
    let (ok, text) = zoni(&["build", "--target", "node", "--emit-c", "tests/addon/zn_boundary.zn", "-o", lib.to_str().unwrap()]);
    assert!(ok && lib.exists(), "{text}");
    let dts = std::fs::read_to_string(dir.join("zn_boundary.d.ts")).unwrap();
    for want in [
        "export declare function add32(a: number, b: number): number;",
        "export declare function mul64(a: bigint, b: bigint): bigint;",
        "export declare function find(data: Uint8Array, b: number): bigint | undefined;",
        "export declare function copy(data: Uint8Array): Uint8Array;",
        "export declare function __proto__(x: number): number;",
        // Reserved words: renamed parameters, and `delete` declared under
        // another name (`zoni_delete` is taken) and exported as itself.
        "declare function _zoni_delete(class_: number, new_: number): number;",
        "export declare function zoni_delete(class_: number, class__: number): number;",
        "export { _zoni_delete as delete };",
    ] {
        assert!(dts.contains(want), "missing {want:?} in\n{dts}");
    }
    assert_declarations_parse(&dir.join("zn_boundary.d.ts"));
    let expected = std::fs::read_to_string(root().join("tests/addon/boundary.expected")).unwrap();
    let mut hosts = vec!["node"];
    if have("bun") {
        hosts.push("bun");
    } else {
        eprintln!("skipping the Bun part: bun not installed");
    }
    for host in hosts {
        let out = Command::new(host).arg(root().join("tests/addon/boundary.cjs")).arg(&lib).output().unwrap();
        assert!(out.status.success(), "{host}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{host}");
    }
    // The declarations the addon uses instead of node_api.h.
    let node = Command::new("node").args(["-p", "process.execPath"]).output().unwrap();
    let include = Path::new(String::from_utf8_lossy(&node.stdout).trim()).join("../../include/node");
    if include.join("node_api.h").exists() {
        let out = Command::new("clang")
            .args(["-std=gnu11", "-fsyntax-only", "-Werror", "-Wno-unused", "-DZN_USE_NODE_API_H", "-DZN_CHECK_DECLS", "-I"])
            .arg(&include)
            .arg(dir.join("zn_boundary.c"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    } else {
        eprintln!("skipping the header check: no node_api.h next to node");
    }
    // A declaration file zoni wrote is replaced; anyone else's is not.
    let (ok, text) = zoni(&["build", "--target", "node", "tests/addon/zn_boundary.zn", "-o", lib.to_str().unwrap()]);
    assert!(ok, "rebuilding over a generated .d.ts: {text}");
    let mine = dir.join("mine.d.ts");
    std::fs::write(&mine, "export declare function handWritten(): void;\n").unwrap();
    let (ok, text) = zoni(&["build", "--target", "node", "tests/addon/zn_boundary.zn", "-o", dir.join("mine.node").to_str().unwrap()]);
    assert!(!ok && text.contains("was not generated by zoni"), "{text}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "export declare function handWritten(): void;\n");
    assert!(!dir.join("mine.node").exists() && !dir.join("mine.c").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The declarations are valid TypeScript: checked by `tsc` if installed,
/// else parsed by Bun's transpiler (which rejects reserved words as names
/// too).
fn assert_declarations_parse(dts: &Path) {
    if have("tsc") {
        let out = Command::new("tsc").args(["--noEmit", "--strict"]).arg(dts).output().unwrap();
        assert!(out.status.success(), "tsc: {}", String::from_utf8_lossy(&out.stdout));
    } else if have("bun") {
        let mts = dts.with_extension("check.mts");
        std::fs::copy(dts, &mts).unwrap();
        let out = Command::new("bun").args(["build", "--no-bundle"]).arg(&mts).output().unwrap();
        assert!(out.status.success(), "bun: {}", String::from_utf8_lossy(&out.stderr));
        let _ = std::fs::remove_file(&mts);
    } else {
        eprintln!("skipping the declaration parse: needs tsc or bun");
    }
}

/// Shared memory at the boundary (journal E28 addendum): a Uint8Array over
/// a SharedArrayBuffer that a worker writes with Atomics during the calls is
/// copied first, under Node and under Bun (whose napi_is_arraybuffer
/// answers true for shared memory), so a function whose bounds checks were
/// proved away reads one snapshot and stays in bounds.
#[test]
fn addon_shared_memory() {
    if !have("clang") || !have("node") {
        eprintln!("skipping: needs clang and node");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-addon-race-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("race.node");
    let (ok, text) = zoni(&["build", "--target", "node", "tests/addon/race.zn", "-o", lib.to_str().unwrap()]);
    assert!(ok, "{text}");
    if !text.contains("run-time checks are omitted") {
        eprintln!("note: no trap proof (Z3 missing?), so the race cannot read out of bounds here");
    }
    let mut hosts = vec!["node"];
    if have("bun") {
        hosts.push("bun");
    }
    for host in hosts {
        let out = Command::new("timeout").arg("60").arg(host).arg(root().join("tests/addon/race.cjs")).arg(&lib).output().unwrap();
        assert!(out.status.success(), "{host}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n", "{host}");
        // Constructors forged while the addon loads must not put the host on
        // the path that trusts its own check.
        let out = Command::new("timeout").arg("60").arg(host).arg(root().join("tests/addon/forged.cjs")).arg(&lib).output().unwrap();
        assert!(out.status.success(), "{host}: {} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Worker threads that exit leave no arena behind: blocks larger than the
/// retained one are freed after each call, and the rest when the
/// environment is torn down.
#[test]
fn addon_worker_memory() {
    if !have("clang") || !have("node") {
        eprintln!("skipping: needs clang and node");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-addon-workers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("zn_boundary.node");
    let (ok, text) = zoni(&["build", "--target", "node", "tests/addon/zn_boundary.zn", "-o", lib.to_str().unwrap()]);
    assert!(ok, "{text}");
    let mut hosts = vec!["node"];
    if have("bun") {
        hosts.push("bun");
    }
    for host in hosts {
        let out = Command::new("timeout").arg("120").arg(host).arg(root().join("tests/addon/workers.cjs")).arg(&lib).output().unwrap();
        assert!(out.status.success(), "{host}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n", "{host}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// With Rattle and Bazel: the ledger's contract is proved about the compiled
/// code, and no planted mistake's is.
#[test]
fn rattle_proves_contracts() {
    if std::env::var_os("ZONI_RATTLE").is_none() || std::env::var_os("ZONI_BAZEL").is_none() {
        return;
    }
    let out_dir = std::env::temp_dir().join(format!("zoni-rattle-contracts-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&out_dir);
    let cases = [
        ("examples/ledger/transfer.zn", "`transfer`: Rattle proved 9 ensures clause(s) (1 implied by the declaration)"),
        ("examples/ledger/transfer.zn", "`outcome`: Rattle proved 4 ensures clause(s)"),
        ("examples/ledger/mistakes/omitted-credit.zn", "`transfer`: 6 ensures clause(s) (1 implied by the declaration) left out"),
        ("examples/ledger/mistakes/rejects-all.zn", "`transfer`: 6 ensures clause(s) (1 implied by the declaration) left out"),
        ("examples/ledger/mistakes/allocating-helper.zn", "`transfer`: 6 ensures clause(s) (1 implied by the declaration) left out"),
        // `result.unwrap() == 0` on `None` and a narrowing cast are not defined.
        ("tests/soundness/contract_well_defined.zn", "`f`: 1 ensures clause(s) left out"),
        ("tests/rattle/contracts.zn", "`ob`: Rattle proved 2 ensures clause(s)"),
        ("tests/rattle/contracts.zn", "`oi`: Rattle proved 2 ensures clause(s)"),
        ("tests/rattle/contracts.zn", "`wrong`: 1 ensures clause(s) and `result == body` left out"),
        // Loops, from their Core invariants (journal E17).
        // Clauses on the bytes have no Rattle translation (journal E24).
        ("tests/rattle/loops.zn", "`total`: Rattle proved 2 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`total_wrong`: 1 ensures clause(s) left out"),
        ("tests/rattle/loops.zn", "`count_to`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`bump_by`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`bumped`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`grid`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`no_invariant`: 1 ensures clause(s) left out"),
        ("tests/conformance/zn_loops.zn", "`isqrt`: Rattle proved 2 ensures clause(s)"),
        ("tests/conformance/zn_loops.zn", "`clamp_add`: Rattle proved 4 ensures clause(s)"),
        ("bench/http/headers.zn", "`parse_uint`: Rattle proved 2 ensures clause(s)"),
        ("bench/http/headers.zn", "`next_line`: Rattle proved 3 ensures clause(s)"),
        ("bench/http/headers.zn", "`value_start`: Rattle proved 2 ensures clause(s)"),
        ("bench/http/headers.zn", "`content_length_of`: Rattle proved 2 ensures clause(s)"),
        // One function's broken invariants cost only its contract (E20).
        ("tests/rattle/recovery.zn", "`first`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/recovery.zn", "`dead`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/recovery.zn", "`vb`: 1 ensures clause(s) left out"),
        ("tests/rattle/recovery.zn", "`plain`: Rattle proved 1 ensures clause(s) and `result == body`"),
        // TypeScript, restated over the lowered integer types (journal E19).
        ("tests/rattle/ts_contracts.ts", "`readLength`: Rattle proved 2 ensures clause(s)"),
        ("tests/rattle/ts_contracts.ts", "`readLengthOffByOne`: 1 ensures clause(s) left out"),
        ("tests/rattle/ts_contracts.ts", "`readLengthRounding`: contract not stated to Rattle: number lowering found no exact integer restatement"),
        ("tests/rattle/ts_contracts.ts", "`clampTo`: contract not stated to Rattle"),
        ("tests/rattle/ts_contracts.ts", "`scaled`: Rattle proved `result == body` about the compiled code, for every call that returns; 1 clause(s) have no exact integer restatement"),
        ("tests/soundness/ts_review2.ts", "`doWhileProved`: Rattle proved 1 ensures clause(s)"),
        ("tests/soundness/ts_review2.ts", "`doWhileExit`: 1 ensures clause(s) left out"),
    ];
    // One build per file.
    let mut reports = std::collections::HashMap::new();
    for (file, want) in cases {
        let (ok, text) = reports.entry(file).or_insert_with(|| {
            let out = Command::new(env!("CARGO_BIN_EXE_zoni"))
                .current_dir(root())
                .args(["build", "--backend", "rattle", "--proved", file, "-o"])
                .arg(out_dir.join("prog"))
                .output()
                .unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stderr).to_string())
        });
        assert!(*ok && text.contains(want), "{file}: want `{want}` in\n{text}");
    }
}

/// `zoni challenge` (journal E24). The contract `readLength` had before E24
/// only bounds the result, so a constant-zero implementation (and a wrong
/// byte order) satisfies every obligation. The strengthened contract in
/// `examples/packet/packet.ts` kills every mutant.
#[test]
fn challenge_finds_weak_specifications() {
    if z3().is_none() {
        eprintln!("skipping: z3 not available (set ZONI_Z3)");
        return;
    }
    let report = |file: &str| -> serde_json::Value {
        let (_, text) = zoni(&["challenge", "--json", "--function", "readLength", file]);
        let line = text.lines().find(|l| l.starts_with("{\"zoni_challenge\"")).unwrap_or_else(|| panic!("no report in {text}"));
        let doc: serde_json::Value = serde_json::from_str(line).unwrap();
        doc["functions"][0].clone()
    };
    let survivors = |f: &serde_json::Value| -> Vec<serde_json::Value> {
        f["mutants"].as_array().unwrap().iter().filter(|m| m["outcome"] == "survived").cloned().collect()
    };

    // The old, weak contract.
    let weak = report("tests/challenge/weak_read_length.ts");
    assert!(weak["skipped"].is_null(), "{weak}");
    let s = survivors(&weak);
    let zero = s
        .iter()
        .find(|m| m["family"] == "constant-return" && m["description"].as_str().unwrap().ends_with("returns Some(0)"))
        .unwrap_or_else(|| panic!("no constant-zero survivor in {weak}"));
    // A concrete input on which the wrong implementation differs.
    assert!(zero["input"].as_str().unwrap().starts_with("bytes = hex:") && zero["mutant"] == "returns 0", "{zero}");
    assert!(s.iter().any(|m| m["family"] == "byte-order"), "{weak}");
    // Running it twice gives the same report.
    assert_eq!(weak, report("tests/challenge/weak_read_length.ts"));

    // The strengthened contract: every mutant is killed by the proof.
    let strong = report("examples/packet/packet.ts");
    assert!(strong["skipped"].is_null(), "{strong}");
    assert!(survivors(&strong).is_empty() && strong["possibly_equivalent"] == 0, "{strong}");
    assert_eq!(strong["killed"], strong["generated"]);
    let families: std::collections::BTreeSet<&str> = strong["mutants"].as_array().unwrap().iter().map(|m| m["family"].as_str().unwrap()).collect();
    for f in ["constant-return", "always", "byte-order", "off-by-one", "arithmetic", "swap-operands", "condition"] {
        assert!(families.contains(f), "no {f} mutant in {strong}");
    }
    let (ok, _) = zoni(&["challenge", "examples/packet/packet.ts", "--function", "readLength"]);
    assert!(ok, "no survivors: exit 0");
}

/// The JSON validator (`examples/json`) on its fixed corpus: every case's
/// expected answer was computed by `JSON.parse` behind a fatal `TextDecoder`
/// (`examples/json/corpus.mjs`, which `examples/json/difftest.py` also checks
/// against the committed file). Core and lowered Core always run; the C build
/// (with its trap proofs, when Z3 is available) and the TypeScript under Node
/// run when Clang and Node are installed.
#[test]
fn json_validator_corpus() {
    use zoni_interp::{Interpreter, Value, display_js};
    let text = std::fs::read_to_string(root().join("examples/json/corpus.tsv")).unwrap();
    let cases: Vec<(&str, &str, &str)> = text
        .lines()
        .map(|l| {
            let mut it = l.split('\t');
            (it.next().unwrap(), it.next().unwrap(), it.next().unwrap())
        })
        .collect();
    assert!(cases.len() > 5000, "{} cases", cases.len());
    let unhex = |h: &str| -> Vec<u8> {
        let h = h.strip_prefix("hex:").unwrap();
        (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
    };
    let path = root().join("examples/json/json.ts");
    let src = zoni_core::SourceFile::new("examples/json/json.ts", std::fs::read_to_string(&path).unwrap());
    let out = zoni_ts::lower(&src);
    assert!(!out.diagnostics.iter().any(|d| d.is_error()), "json.ts does not translate");
    let (lowered, _) = zoni_codegen::numbers::lower_numbers(&out.module);
    let check = |label: &str, got: &[String]| {
        assert_eq!(got.len(), cases.len(), "{label}: {} results", got.len());
        let wrong: Vec<String> = cases
            .iter()
            .zip(got)
            .filter(|((_, _, want), g)| g.as_str() != *want)
            .take(10)
            .map(|((f, h, want), g)| format!("{f} {h}: expected {want}, got {g}"))
            .collect();
        assert!(wrong.is_empty(), "{label} disagrees with JSON.parse:\n{}", wrong.join("\n"));
    };
    for (label, m) in [("Core", &out.module), ("lowered Core", &lowered)] {
        let got: Vec<String> = cases
            .iter()
            .map(|(f, h, _)| match Interpreter::new(m).call_by_name(f, vec![Value::bytes(&unhex(h))]) {
                Ok(v) => display_js(&v),
                Err(t) => format!("trap: {}", t.kind.describe()),
            })
            .collect();
        check(label, &got);
    }
    let input: String = cases.iter().map(|(f, h, _)| format!("{f}\t{h}\n")).collect();
    let batch = |cmd: &mut Command| -> Vec<String> {
        use std::io::Write;
        let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let data = input.clone();
        let writer = std::thread::spawn(move || stdin.write_all(data.as_bytes()));
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap().unwrap();
        assert!(out.status.success(), "{cmd:?} failed");
        String::from_utf8_lossy(&out.stdout).lines().map(|s| s.to_string()).collect()
    };
    if have("clang") {
        let dir = std::env::temp_dir().join(format!("zoni-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("json");
        let (ok, text) = zoni(&["build", "examples/json/json.ts", "-o", exe.to_str().unwrap()]);
        assert!(ok, "{text}");
        if z3().is_some() {
            assert!(text.contains("`scan`: Z3 proved the lowered code free of traps"), "{text}");
        }
        check("the C build", &batch(&mut Command::new(&exe)));
        let _ = std::fs::remove_dir_all(&dir);
    } else {
        eprintln!("skipping the C build: needs clang");
    }
    if have("node") {
        let runner = root().join("tools/node-runner.mjs");
        check("Node", &batch(Command::new("node").arg(runner).arg(&path)));
    } else {
        eprintln!("skipping Node: not installed");
    }
}

/// The C executable's batch protocol reads lines of any length. A fixed
/// 1 MiB buffer used to split a longer line into several cases, each
/// answered, so the outputs no longer lined up with the inputs (found with
/// the JSON corpus, whose deepest case is a 2.4 MB line).
#[test]
fn native_batch_lines_of_any_length() {
    if !have("clang") {
        eprintln!("skipping: needs clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-batch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("sniff");
    let (ok, text) = zoni(&["build", "examples/binary/sniff.ts", "-o", exe.to_str().unwrap()]);
    assert!(ok, "{text}");
    // 700,000 bytes of text, then the same with a NUL at the end: 1.4 MB lines.
    let long = "61".repeat(700_000);
    let input = format!("looksBinary\thex:{long}\nlooksBinary\thex:{long}00\nlooksBinary\thex:00\n");
    use std::io::Write;
    let mut child = Command::new(&exe).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    // Only the first 8000 bytes are scanned, so the trailing NUL is not seen.
    assert_eq!(String::from_utf8_lossy(&out.stdout), "false\nfalse\ntrue\n");
    let _ = std::fs::remove_dir_all(&dir);
}
