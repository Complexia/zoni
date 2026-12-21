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
    for dir in ["tests/conformance", "examples/packet", "examples/http", "examples/http/tasks", "examples/ledger", "examples/ledger/mistakes", "examples/binary"] {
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
            failures.push(format!("{}:\n{text}", p.display()));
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
        check_rejected(&p);
    }
}

/// `zoni check` rejects `p` with each code of its `// expect:` lines, with
/// none of its `// expect-not:` lines, and with a message containing the
/// text of each `// message:` line.
fn check_rejected(p: &Path) {
    let text = std::fs::read_to_string(p).unwrap();
    let lines = |prefix: &str| -> Vec<String> { text.lines().filter_map(|l| l.trim().strip_prefix(prefix)).map(|c| c.trim().to_string()).collect() };
    let want = lines("// expect: ");
    assert!(!want.is_empty(), "{} has no `// expect:` lines", p.display());
    let out = Command::new(env!("CARGO_BIN_EXE_zoni")).arg("check").arg("--json").arg(p).output().unwrap();
    assert!(!out.status.success(), "{} was accepted", p.display());
    let got = String::from_utf8_lossy(&out.stdout);
    for w in want {
        assert!(got.contains(&format!("\"code\":\"{w}\"")), "{}: expected {w}, got:\n{got}", p.display());
    }
    for w in lines("// expect-not: ") {
        assert!(!got.contains(&format!("\"code\":\"{w}\"")), "{}: did not expect {w}, got:\n{got}", p.display());
    }
    for w in lines("// message: ") {
        assert!(got.contains(&w), "{}: expected a message with {w:?}, got:\n{got}", p.display());
    }
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files_under(&p, out);
        } else if p.extension().is_some_and(|x| x == "ts" || x == "cts" || x == "mts" || x == "js") {
            out.push(p);
        }
    }
}

/// How Node loads a file (an ES module or CommonJS, by extension, package
/// `"type"` or syntax) decides its early errors (tests/commonjs/README.md).
/// A file with `// run: f args..` lines is accepted, and `zoni run` prints
/// what Node prints for each call; a file with `// expect:` lines is
/// rejected (with the text of its `// message:` lines), and Node refuses to
/// load it with the error text of its `// node:` lines, both when it runs the
/// file (`node f.ts`) and when it imports it, as the runner
/// (tools/node-runner.mjs) does. Each `// node:` text is looked for in
/// either error: they can differ (Node retries an ambiguous file that fails
/// to compile as CommonJS as an ES module, whose error it reports when
/// imported). A file with a `// direct: loads` line is one Node runs but
/// does not import (see `add_package_config_cases`).
///
/// The fixtures run from a copy in a fresh directory whose own
/// `package.json` has no `"type"`, so no `package.json` above it can change
/// how they load. The copy adds the cases that are better not committed:
/// invalid package configs, and symbolic links (Node decides by the real
/// path).
#[test]
fn module_kinds_follow_node() {
    let bin = env!("CARGO_BIN_EXE_zoni");
    let node = have("node");
    if !node {
        eprintln!("module_kinds_follow_node: skipped: node not found (Zoni's side is checked, Node's is not)");
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("zoni-commonjs-{}-{stamp}", std::process::id()));
    copy_dir(&root().join("tests/commonjs"), &dir);
    std::fs::write(dir.join("package.json"), "{}").unwrap();
    add_package_config_cases(&dir);
    add_bom_cases(&dir);
    #[cfg(unix)]
    add_symlink_cases(&dir);

    let mut files = vec![];
    files_under(&dir, &mut files);
    files.sort();
    assert!(files.len() >= 30, "{files:?}");
    let (mut accepted, mut rejected) = (0, 0);
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        let runs: Vec<Vec<&str>> = text.lines().filter_map(|l| l.strip_prefix("// run: ")).map(|r| r.split_whitespace().collect()).collect();
        if runs.is_empty() {
            check_rejected(p);
            let want: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("// node: ")).collect();
            assert!(!want.is_empty(), "{} has no `// node:` line with the error Node reports", p.display());
            if node {
                let direct = Command::new("node").arg(p).output().unwrap();
                if text.lines().any(|l| l == "// direct: loads") {
                    assert!(direct.status.success(), "Node fails to run {}: {}", p.display(), String::from_utf8_lossy(&direct.stderr));
                } else {
                    assert!(!direct.status.success(), "Node runs {}, which Zoni rejects", p.display());
                }
                let imported = Command::new("node").arg(root().join("tools/node-runner.mjs")).arg(p).stdin(std::process::Stdio::null()).output().unwrap();
                assert!(!imported.status.success(), "Node imports {}, which Zoni rejects", p.display());
                let err = format!("{}\n{}", String::from_utf8_lossy(&direct.stderr), String::from_utf8_lossy(&imported.stderr));
                for w in want {
                    assert!(err.contains(w), "{}: Node should fail with {w:?}, but reports:\n{err}", p.display());
                }
            }
            rejected += 1;
            continue;
        }
        let out = Command::new(bin).arg("check").arg(p).output().unwrap();
        assert!(out.status.success(), "{}:\n{}", p.display(), String::from_utf8_lossy(&out.stdout));
        for run in runs {
            let out = Command::new(bin).arg("run").arg(p).args(&run).output().unwrap();
            let zoni = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert!(out.status.success(), "{} {run:?}: {}", p.display(), String::from_utf8_lossy(&out.stderr));
            if !node {
                continue;
            }
            let mut child = Command::new("node")
                .arg(root().join("tools/node-runner.mjs"))
                .arg(p)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            {
                use std::io::Write;
                writeln!(child.stdin.take().unwrap(), "{}", run.join("\t")).unwrap();
            }
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "Node fails on {} {run:?}: {}", p.display(), String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), zoni, "{} {run:?}", p.display());
        }
        accepted += 1;
    }
    let _ = std::fs::remove_dir_all(&dir);
    if node {
        eprintln!("module_kinds_follow_node: {accepted} accepted and {rejected} rejected files agree with Node");
    } else {
        eprintln!("module_kinds_follow_node: {accepted} accepted and {rejected} rejected files checked against their expectations only; the comparison with Node was skipped: node not found");
    }
}

/// Node 26 strips types only from `.ts`, `.mts` and `.cts` files (named in
/// lowercase). It runs a `.tsx`, `.TS`, `.MTS` or `.js` file as JavaScript,
/// where a type annotation is a `SyntaxError`, so `zoni check` refuses such
/// a file. `zoni analyze` still scores a `.tsx` file: it measures
/// TypeScript in general.
#[test]
fn unstripped_extensions_are_refused() {
    let bin = env!("CARGO_BIN_EXE_zoni");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("zoni-extensions-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{}").unwrap();
    let source = "function f(x: number): number {\n  \"use native\"\n  return x + 1\n}\n\nmodule.exports = { f }\n";
    let node = have("node");
    for ext in ["tsx", "TS", "MTS", "Cts", "js", "cjs"] {
        let p = dir.join(format!("f.{ext}"));
        std::fs::write(&p, source).unwrap();
        let out = Command::new(bin).args(["check", "--json"]).arg(&p).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success() && text.contains(&format!("Node does not strip types from a `.{ext}` file")), "{ext}: {text}");
        if node {
            let out = Command::new("node").arg(&p).output().unwrap();
            assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("SyntaxError"), "Node runs f.{ext}");
        }
    }
    let ok = dir.join("g.ts");
    std::fs::write(&ok, source).unwrap();
    assert!(Command::new(bin).arg("check").arg(&ok).output().unwrap().status.success());
    let out = Command::new(bin).args(["analyze", "--json"]).arg(dir.join("f.tsx")).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("\"eligible\": 1"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// A file with repeated parameter names: sloppy CommonJS accepts it, an ES
/// module does not.
const DUP_PARAMS: &str = "function f(x: number, x: number): number {\n  \"use native\"\n  return x + 1\n}\n\nmodule.exports = { f }\n";

/// Packages whose `package.json` Node 26 reads in a particular way (see
/// compiler/typescript/src/package.rs): it skips one UTF-8 byte order mark,
/// ignores a `"type"` other than `"module"` or `"commonjs"` (also after a
/// valid one), compares keys as written but unescapes values, skips other
/// values by counting brackets and ignores what follows the object; it
/// refuses ("Invalid package config") a file that is not UTF-8, does not
/// start with `{` or end with `}`, has a malformed top level, or whose
/// `"type"` or `"name"` (any duplicate included) is not a string. When it
/// imports a `.ts` file (as the runner does, and as Node loads an ES module),
/// it also parses `"exports"` and `"imports"` with `JSON.parse`; it does not
/// for a `.cts` or `.mts` file, nor to run a CommonJS `.ts` file directly.
fn add_package_config_cases(dir: &Path) {
    let invalid = "// expect: ZT0001\n// message: is invalid\n// node: Invalid package config\n";
    let dup = "// expect: ZT0001\n// message: the parameter `x` is declared twice\n// node: Duplicate parameter name not allowed in this context\n";
    let sloppy = "// run: f 2 3\n";
    let json = "// expect: ZT0001\n// message: is not valid JSON\n// node: is not valid JSON\n";
    let json_imported = "// expect: ZT0001\n// message: is not valid JSON\n// node: is not valid JSON\n// direct: loads\n";
    let esm = "export function f(x: number): number {\n  \"use native\"\n  return x + 1\n}\n";
    let cases: &[(&str, &[u8], &str, &str)] = &[
        ("bom-module", b"\xef\xbb\xbf{\"type\":\"module\"}", dup, DUP_PARAMS),
        ("bom-commonjs", b"\xef\xbb\xbf{\"type\":\"commonjs\"}", sloppy, DUP_PARAMS),
        ("type-other", b"{\"type\":\"Module\"}", sloppy, DUP_PARAMS),
        ("type-empty", b"{\"type\":\"\"}", sloppy, DUP_PARAMS),
        ("duplicate-type", b"{\"type\":\"commonjs\",\"type\":\"module\"}", dup, DUP_PARAMS),
        ("duplicate-type-other", b"{\"type\":\"module\",\"type\":\"Module\"}", dup, DUP_PARAMS),
        ("escaped-key", b"{\"typ\\u0065\":\"module\"}", sloppy, DUP_PARAMS),
        ("escaped-value", b"{\"type\":\"modul\\u0065\"}", dup, DUP_PARAMS),
        ("trailing-brace", b"{\"type\":\"module\"}}", dup, DUP_PARAMS),
        ("trailing-object", b"{\"type\":\"commonjs\"} {\"type\":\"module\"}", sloppy, DUP_PARAMS),
        ("skipped-values", b"{\"a\": [1,,2], \"b\": tru, \"c\": [}, \"main\": 5, \"type\":\"module\"}", dup, DUP_PARAMS),
        ("exports-not-json", b"{\"exports\": [1,,]}", json, esm),
        ("imports-not-json", b"{\"type\": \"module\", \"imports\": [1,,]}", json, DUP_PARAMS),
        ("exports-not-json-commonjs", b"{\"exports\": [1,,]}", json_imported, DUP_PARAMS),
        ("trailing-garbage", b"{\"type\":\"module\"} x", invalid, DUP_PARAMS),
        ("trailing-comma", b"{\"type\": \"module\",}", invalid, DUP_PARAMS),
        ("missing-comma", b"{\"type\": \"module\" \"a\": 1}", invalid, DUP_PARAMS),
        ("unclosed-value", b"{\"a\": [1, \"type\": \"module\"}", invalid, DUP_PARAMS),
        ("empty-file", b"", invalid, DUP_PARAMS),
        ("whitespace-file", b"  \n", invalid, DUP_PARAMS),
        ("type-number", b"{\"type\": 5}", invalid, DUP_PARAMS),
        ("type-null", b"{\"type\": null}", invalid, DUP_PARAMS),
        ("type-array", b"{\"type\": [\"module\"]}", invalid, DUP_PARAMS),
        ("type-bad-escape", b"{\"type\": \"modul\\x\"}", invalid, DUP_PARAMS),
        ("not-an-object", b"[\"module\"]", invalid, DUP_PARAMS),
        ("name-number", b"{\"name\": 5}", invalid, DUP_PARAMS),
        ("duplicate-type-number", b"{\"type\": 5, \"type\": \"module\"}", invalid, DUP_PARAMS),
        ("not-utf8", b"{\"type\": \"commonjs\", \"description\": \"\xff\"}", invalid, DUP_PARAMS),
        ("control-character", b"{\"type\": \"commonjs\", \"description\": \"\t\"}", invalid, DUP_PARAMS),
    ];
    let root = dir.join("package-configs");
    for (name, json, header, body) in cases {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("package.json"), json).unwrap();
        std::fs::write(d.join("p.ts"), format!("// Generated by module_kinds_follow_node: package.json is {:?}.\n{header}{body}", String::from_utf8_lossy(json))).unwrap();
    }
    // Node parses `"exports"` only to import a `.ts` file, not a `.cts` one.
    std::fs::write(root.join("exports-not-json-commonjs/q.cts"), format!("{sloppy}{DUP_PARAMS}")).unwrap();
}

/// Node strips one byte order mark before it reads a hashbang. (Generated:
/// a byte order mark is invisible in the checkout.)
fn add_bom_cases(dir: &Path) {
    std::fs::write(dir.join("bom_hashbang.ts"), format!("\u{feff}#!/usr/bin/env node\n// run: f 2 3\n{DUP_PARAMS}")).unwrap();
    std::fs::write(dir.join("bom_hashbang_strict.ts"), format!("\u{feff}#!/usr/bin/env node\n// expect: ZT0001\n// message: the parameter `x` is declared twice\n// node: Duplicate parameter name not allowed in this context\n\"use strict\"\n{DUP_PARAMS}")).unwrap();
}

/// Node decides a file's kind by its real path: the extension and the
/// nearest `package.json` of the file a symbolic link points to count, not
/// the link's.
#[cfg(unix)]
fn add_symlink_cases(dir: &Path) {
    use std::os::unix::fs::symlink;
    // A link in an ES module package to a CommonJS package's file, and back.
    symlink("../commonjs-package/sloppy.ts", dir.join("module-package/link_to_commonjs.ts")).unwrap();
    symlink("../module-package/dup_params.ts", dir.join("commonjs-package/link_to_module.ts")).unwrap();
    // A linked directory: its real parent's package.json counts.
    symlink("../commonjs-package", dir.join("module-package/linked_dir")).unwrap();
    // A `.mts` link to a sloppy `.ts` file, and a `.ts` link to an `.mts` one.
    symlink("sloppy_dup_params.ts", dir.join("link_to_sloppy.mts")).unwrap();
    std::fs::write(dir.join("strict.mts"), format!("// expect: ZT0001\n// message: the parameter `x` is declared twice\n// node: Duplicate parameter name not allowed in this context\n{DUP_PARAMS}")).unwrap();
    symlink("strict.mts", dir.join("link_to_strict.ts")).unwrap();
    // The extension Node strips types by is the real path's too: a `.js`
    // link to a `.ts` file is stripped, a `.ts` link to a `.js` file is not.
    symlink("sloppy_dup_params.ts", dir.join("link_to_ts.js")).unwrap();
    std::fs::write(dir.join("typed.js"), "// expect: ZT0001\n// message: Node does not strip types from a `.js` file\n// node: Missing initializer in const declaration\nconst n: number = 1\nmodule.exports = { n }\n").unwrap();
    symlink("typed.js", dir.join("link_to_js.ts")).unwrap();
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

    // ZT0106 only for functions that are accepted.
    let check = Command::new(bin).args(["check", "--json"]).arg(root().join("tests/diff/optional_rejected.ts")).output().unwrap();
    let text = String::from_utf8_lossy(&check.stdout);
    assert!(!check.status.success() && text.contains("\"code\":\"ZT0101\"") && !text.contains("ZT0106"), "{text}");

    // `-` would read standard input while the case is checked.
    let out = Command::new(bin)
        .args(["diff", "--no-node"])
        .arg(root().join("tests/diff/case_stdin.ts"))
        .stdin(std::process::Stdio::piped())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("`-` (standard input) cannot be used in a case"), "{text}");
}

/// Every strict-mode reserved parameter name is an early error, not only
/// the first one in the file.
#[test]
fn early_errors_are_each_reported() {
    let out = Command::new(env!("CARGO_BIN_EXE_zoni")).args(["check", "--json"]).arg(root().join("tests/reject/early_reserved_params.ts")).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text.matches("\"code\":\"ZT0001\"").count(), 5, "{text}");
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
        ("examples/ledger/transfer.zn", "`transfer`: Rattle proved 6 ensures clause(s) (1 implied by the declaration)"),
        ("examples/ledger/mistakes/omitted-credit.zn", "`transfer`: 6 ensures clause(s) (1 implied by the declaration) left out"),
        ("examples/ledger/mistakes/rejects-all.zn", "`transfer`: 6 ensures clause(s) (1 implied by the declaration) left out"),
        ("examples/ledger/mistakes/allocating-helper.zn", "`transfer`: 6 ensures clause(s) (1 implied by the declaration) left out"),
        // `result.unwrap() == 0` on `None` and a narrowing cast are not defined.
        ("tests/soundness/contract_well_defined.zn", "`f`: 1 ensures clause(s) left out"),
        ("tests/rattle/contracts.zn", "`ob`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/contracts.zn", "`oi`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/contracts.zn", "`wrong`: 1 ensures clause(s) and `result == body` left out"),
        // Loops, from their Core invariants (journal E17).
        ("tests/rattle/loops.zn", "`total`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`total_wrong`: 1 ensures clause(s) left out"),
        ("tests/rattle/loops.zn", "`count_to`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`bump_by`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`grid`: Rattle proved 1 ensures clause(s)"),
        ("tests/rattle/loops.zn", "`no_invariant`: 1 ensures clause(s) left out"),
        ("tests/conformance/zn_loops.zn", "`isqrt`: Rattle proved 2 ensures clause(s)"),
        ("bench/http/headers.zn", "`parse_uint`: Rattle proved 1 ensures clause(s)"),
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
