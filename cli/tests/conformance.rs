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
    out.push(root().join("tests/rattle/ts_ranges.ts"));
    out.sort();
    out
}

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// The message of a program's `// c-only:` line, if it has one.
fn c_only(p: &Path) -> Option<String> {
    let text = std::fs::read_to_string(p).unwrap();
    text.lines().find_map(|l| l.strip_prefix("// c-only: ")).map(|m| m.trim().to_string())
}

/// `every_engine_agrees` leaves the Rust and Rattle backends out of a program
/// only if the Rust emitter, which they share, refuses it, and says why.
#[test]
fn c_only_programs_are_refused() {
    let mut n = 0;
    let out = std::env::temp_dir().join(format!("zoni-c-only-{}", std::process::id()));
    for p in programs() {
        let Some(want) = c_only(&p) else { continue };
        let (ok, text) = zoni(&["build", "--backend", "rust", p.to_str().unwrap(), "-o", out.to_str().unwrap()]);
        assert!(!ok && text.contains(&want), "{}: {text}", p.display());
        n += 1;
    }
    assert!(n > 0);
}

#[test]
fn every_engine_agrees() {
    let node = have("node");
    let clang = have("clang");
    let rustc = have("rustc");
    let bun = have("bun");
    // Each program is its own `zoni diff` process with its own scratch
    // directory, so a few run at once. Each one also starts compilers and
    // engines, hence a third of the cores.
    let programs = programs();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(vec![]);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get() / 3).clamp(1, 4);
    let run = || {
        while let Some(p) = programs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_zoni"));
            cmd.arg("diff").arg(p).args(["--cases", "150", "--seed", "5"]);
            if !node {
                cmd.arg("--no-node");
            }
            if clang {
                cmd.arg("--native");
                // The Node-API addon, loaded by each host that is installed.
                if node {
                    cmd.arg("--addon");
                }
                if bun {
                    cmd.arg("--addon-bun");
                }
            }
            // `// c-only: message`: a program the Rust and Rattle backends
            // refuse, with that message (see `c_only_programs_are_refused`).
            let c_only = c_only(p).is_some();
            if rustc && !c_only {
                cmd.arg("--rust");
            }
            // A bootstrapped Rattle checkout (see `zoni build --backend rattle`).
            if std::env::var_os("ZONI_RATTLE").is_some() && !c_only {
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
                failures.lock().unwrap().push(format!("{} ({}):\n{text}", p.display(), out.status));
            }
        }
    };
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(run);
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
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

/// A write that the declared effects do not allow is reported with the path
/// to it, here through a call and a view (journal E35).
#[test]
fn undeclared_writes_are_caught() {
    let (ok, text) = zoni(&["verify", "tests/effects/undeclared_write.ts"]);
    assert!(!ok, "{text}");
    for want in ["ZV0101", "`mutate(out)`", "calls `put`", "writes to an element of `a`"] {
        assert!(text.contains(want), "no {want:?} in {text}");
    }
    // Evidence does not say that a function leaves alone what it writes.
    assert!(text.contains("attached, and changed only by the call itself"), "{text}");
}

/// `zoni prove`'s limit per obligation, in milliseconds, where a test
/// requires the proof. The default (10 s of wall-clock time) can run out on a
/// busy machine for a proof that takes two seconds on an idle one.
const PATIENT: &str = "60000";

fn z3() -> Option<String> {
    if let Ok(p) = std::env::var("ZONI_Z3") {
        return Some(p);
    }
    have("z3").then(|| "z3".to_string())
}

/// The zoni under test: this build's, or `ZONI_TEST_BIN` (used to check
/// that a regression test fails on an older binary).
fn zoni_bin() -> PathBuf {
    std::env::var_os("ZONI_TEST_BIN").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_zoni")), PathBuf::from)
}

fn zoni(args: &[&str]) -> (bool, String) {
    let mut cmd = Command::new(zoni_bin());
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
    let (_, text) = zoni(&["prove", "--timeout", PATIENT, "tests/conformance/zn_loops.zn"]);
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

/// Code after an inlined call is checked under the callee's return
/// condition (journal E34). A check it proves unreachable is omitted, and
/// the executable then loops where the callee loops: it never reaches the
/// omitted check. The other functions of `inline_returned.zn` keep their
/// checks and trap.
#[test]
fn inline_return_condition() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-inline-returned-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("prog");
    let (ok, text) = zoni(&["build", "tests/soundness/inline_returned.zn", "-o", exe.to_str().unwrap()]);
    assert!(ok, "{text}");
    for f in ["after_spin", "taken_and"] {
        assert!(text.contains(&format!("`{f}`: Z3 proved the lowered code free of traps")), "{text}");
    }
    for f in ["before_spin", "inside_spin", "skipped_or", "skipped_and", "havoc_exit", "past_depth", "after_recursion", "trap_callee", "arg_before_never", "cond_call"] {
        assert!(!text.contains(&format!("`{f}`: Z3 proved")), "{f}: {text}");
    }
    let bytes = "hex:000102030405060708090a";
    let out = Command::new(&exe).args(["after_spin", "5", bytes]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "5", "{out:?}");
    // `spin_big(n)` never returns for these `n`, so the omitted check after
    // it is never reached: the program is still running when it is stopped.
    if Command::new("timeout").arg("--version").output().is_ok_and(|o| o.status.success()) {
        for (f, n) in [("after_spin", "4000000000"), ("taken_and", "50")] {
            let out = Command::new("timeout").arg("2").arg(&exe).args([f, n, bytes]).output().unwrap();
            assert_eq!(out.status.code(), Some(124), "{f}: {out:?}");
        }
    }
    for (f, n) in [("skipped_or", "200"), ("skipped_and", "200"), ("before_spin", "11"), ("inside_spin", "11")] {
        let out = Command::new(&exe).args([f, n, bytes]).output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{f}: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "trap: index out of bounds", "{f}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    // The helper validator's `scanKey`: `skipWs`'s loop exit reaches it
    // (it kept four open obligations before, E31).
    let (_, text) = zoni(&["prove", "--timeout", PATIENT, "--lowered", "--function", "scanKey", "bench/params/helpers.ts"]);
    assert!(text.starts_with("scanKey\n") && !text.contains("REFUTED") && !text.contains("UNPROVED") && !text.contains("UNKNOWN"), "{text}");
}

/// A modular call's `ensures` is a fact only after the call returned
/// (journal E34, review). A vacuous one (`ensures false` on a callee that
/// never returns) used to "prove" the reads before the call, so their checks
/// were omitted and the executable read out of bounds.
#[test]
fn modular_ensures_need_a_return() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-modular-returned-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("prog");
    let (ok, text) = zoni(&["build", "tests/soundness/modular_returned.zn", "-o", exe.to_str().unwrap()]);
    assert!(ok, "{text}");
    for f in ["after_modular", "after_small"] {
        assert!(text.contains(&format!("`{f}`: Z3 proved the lowered code free of traps")), "{text}");
    }
    for f in ["before_modular", "before_requires", "rec_read", "skipped_modular"] {
        assert!(!text.contains(&format!("`{f}`: Z3 proved")), "{f}: {text}");
    }
    let bytes = "hex:000102030405060708090a";
    // Far enough out that an omitted check faults instead of reading a
    // neighbouring byte.
    for args in [&["before_modular", "100000000000", bytes][..], &["before_requires", "4000000000", bytes], &["rec_read", "100000000000", bytes, "0"], &["skipped_modular", "4000000000", bytes]] {
        let out = Command::new(&exe).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{args:?}: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "trap: index out of bounds", "{args:?}");
    }
    let out = Command::new(&exe).args(["after_small", "7", bytes]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "7", "{out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The JSON demo builds strictly on the C backend (journal E30). `jsonDepth`'s
/// `ensures` is proved through the inlined `scan`, which ends in a
/// `while (true)`: a dead exit of that loop that counted as a return made
/// the result a `Float64` of unknown value, and Z3 gave up (journal E34).
#[test]
fn json_demo_is_strict() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let exe = std::env::temp_dir().join(format!("zoni-json-strict-{}", std::process::id()));
    let (ok, text) = zoni(&["build", "--strict", "examples/json/json.ts", "-o", exe.to_str().unwrap()]);
    let _ = std::fs::remove_file(&exe);
    assert!(ok && text.contains("strict: every requested guarantee is established"), "{text}");
}

/// A contract that can never apply is rejected by a strict build even when
/// dead code leaves the function without obligations (journal E34, review).
#[test]
fn vacuous_contracts_without_obligations() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let exe = std::env::temp_dir().join(format!("zoni-vacuous-dead-{}", std::process::id()));
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/vacuous_dead.zn", "-o", exe.to_str().unwrap()]);
    let _ = std::fs::remove_file(&exe);
    assert!(!ok && text.contains("2 requested guarantee(s) not established"), "{text}");
    for f in ["dead_after_loop", "dead_after_branch"] {
        assert!(text.contains(&format!("`{f}`: contract vacuous")), "{f}: {text}");
    }
}

/// An obligation that does not need an inlined callee's return condition is
/// proved without it (journal E34, review 17): with a budget far below what
/// the callee's floating-point arithmetic would take.
#[test]
fn return_conditions_are_a_second_try() {
    let Some(z3) = z3() else {
        eprintln!("skipping: needs z3");
        return;
    };
    let file = "tests/soundness/inline_hard_callee.zn";
    let src = zoni_core::SourceFile::new(file, std::fs::read_to_string(root().join(file)).unwrap());
    let m = zoni_zn::lower(&src).module;
    let opts = zoni_prove::Options { z3, timeout_ms: 60_000, inline_depth: 4, dump: None, stop_at_failure: true, rlimit: 200_000, early_exit: None, retry_as_doubles: false };
    let proofs = zoni_prove::prove_module(&m, &opts);
    for f in ["after_hard", "after_join", "after_loop"] {
        let p = proofs.iter().find(|p| p.name == f).unwrap();
        assert!(p.all_proved(), "{f}: {:?}", p.obligations);
    }
}

/// A measure proved only because an earlier call never returns (journal E34)
/// does not make the function terminate (journal E32).
#[test]
fn measures_after_calls_that_never_return() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let exe = std::env::temp_dir().join(format!("zoni-measures-after-calls-{}", std::process::id()));
    let (ok, text) = zoni(&["build", "--strict", "tests/soundness/ts_measures_after_calls.ts", "-o", exe.to_str().unwrap()]);
    let _ = std::fs::remove_file(&exe);
    assert!(!ok && text.contains("2 requested guarantee(s) not established"), "{text}");
    assert!(text.contains("`afterSpin`: termination not established: it can call `spin`, which is not shown to terminate"), "{text}");
    assert!(text.contains("`skippedCall`: termination not established: refuted"), "{text}");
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
    let (ok, text) = zoni(&["prove", "--timeout", PATIENT, "--lowered", "tests/conformance/ts_guard_contracts.ts"]);
    assert!(ok, "{text}");
    let (ok, text) = zoni(&["build", "tests/conformance/ts_guard_contracts.ts", "-o", &std::env::temp_dir().join(format!("zoni-guard-{}", std::process::id())).to_string_lossy()]);
    assert!(ok, "{text}");
    for f in ["inc", "inc.guarded"] {
        assert!(text.contains(&format!("`{f}`: Z3 proved the lowered code free of traps")), "{text}");
    }
}

/// Parameter facts (journal E31): the specialization iteration settles when
/// a result feeds its own argument, one parameter that never settles costs
/// only itself, each specialized parameter's range is a `requires`, and a
/// source `requires` over one is restated. Z3 then proves the lowered
/// functions that it refuted before.
#[test]
fn param_facts() {
    let file = "tests/conformance/ts_param_facts.ts";
    let (ok, core) = zoni(&["core", "--lower", file]);
    assert!(ok, "{core}");
    let func = |name: &str| -> String {
        let at = core.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no `{name}` in\n{core}"));
        core[at..].split("\n}\n").next().unwrap().to_string()
    };
    for (f, sig, req) in [
        ("skip", "fn skip(data: &[u8], start: i64) -> i64", Some("requires 0i64 <= start\n")),
        ("back", "fn back(data: &[u8], end: i64) -> i64", None),
        ("pick", "fn pick(data: &[u8], what: i64) -> f64", Some("requires (0i64 <= what) && (what <= 1i64)\n")),
        ("count", "fn count(data: &[u8], what: i64) -> f64", Some("requires (0i64 <= what) && (what <= 1i64)\n")),
        ("at", "fn at(data: &[u8], i: i64) -> i64", Some("requires 0i64 <= i\nrequires (i >= 0i64) && (i < (data.len as i64))\n")),
    ] {
        let body = func(f);
        assert!(body.starts_with(sig), "{body}");
        if let Some(req) = req {
            assert!(body.contains(req), "{body}");
        }
    }
    // The read in `skip` is proved in bounds (the range's lower bound
    // reached 0), so it is a plain index.
    assert!(func("skip").contains("data[i as usize]"), "{core}");
    // `dec`'s argument never settles: it stays a double, alone.
    assert!(func("dec").starts_with("fn dec(x: f64) -> f64"), "{core}");
    // The dead branch's `h(k + 2)` is not observed (review 14).
    assert!(func("h").starts_with("fn h(x: i64) -> i64"), "{core}");
    // The stated ranges and inferred invariants hold when checked at run time.
    for (f, arg, want) in [("words", "hex:20206162636420206566", "6"), ("wordsBack", "hex:20206162636420206566", "6"), ("total", "hex:00ff2041", "5"), ("spaces", "hex:612062", "0"), ("drift", "hex:202020", "-3")] {
        let (ok, text) = zoni(&["run", "--lowered", "--contracts", file, f, arg]);
        assert!(ok && text.trim() == want, "{f}: {text}");
    }
    if z3().is_none() {
        eprintln!("skipping the proofs: z3 not available (set ZONI_Z3)");
        return;
    }
    // A callee with a `requires` but no `ensures` is inlined, so its caller
    // keeps its trap proof (review 14).
    if have("clang") {
        let exe = std::env::temp_dir().join(format!("zoni-param-facts-{}", std::process::id()));
        let (ok, text) = zoni(&["build", file, "-o", exe.to_str().unwrap()]);
        assert!(ok && text.contains("`readTwo`: Z3 proved the lowered code free of traps"), "{text}");
        let _ = std::fs::remove_file(&exe);
    }
    // `total` keeps one open obligation about its `f64` sum, which no
    // parameter fact bounds; nothing may be refuted.
    for f in ["skip", "back", "at", "total", "count", "spaces"] {
        // One function at a time: other functions of the file have open
        // obligations, which would each wait out the longer limit.
        let limit = if f == "total" { "10000" } else { PATIENT };
        let (_, block) = zoni(&["prove", "--timeout", limit, "--lowered", "--function", f, file]);
        assert!(block.starts_with(&format!("{f}\n")) && block.contains("obligations proved"), "no {f} in {block}");
        assert!(!block.contains("REFUTED"), "{block}");
        if f != "total" {
            assert!(!block.contains("UNPROVED") && !block.contains("UNKNOWN"), "{block}");
        }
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
    // Files are independent; the slow ones wait on solver timeouts. Each
    // proves its functions in parallel, and a solver starved of time gives
    // up, so only a few files run at once.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut n = 0;
        while let Some(p) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            n += check_soundness_file(p);
        }
        n
    };
    let counts: Vec<usize> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..3).map(|_| sc.spawn(work)).collect();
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
        let statuses_of = |row: &serde_json::Value| -> Vec<String> { row["obligations"].as_array().unwrap().iter().map(|o| o["status"].as_str().unwrap().to_string()).collect() };
        let holds = |statuses: &[String]| match want {
            "proved" => statuses.iter().all(|s| s == "proved"),
            "refuted" => statuses.iter().any(|s| s == "refuted"),
            "unproved" => !statuses.iter().all(|s| s == "proved") && !statuses.iter().any(|s| s == "refuted"),
            // Never proved; the solver may or may not find the counterexample.
            "not-proved" => !statuses.iter().all(|s| s == "proved"),
            // Exactly this many refuted: the others are not blamed on the same input.
            w if w.starts_with("refuted ") => statuses.iter().filter(|s| *s == "refuted").count().to_string() == w["refuted ".len()..],
            w => panic!("{rel}: unknown expectation {w}"),
        };
        let mut statuses = statuses_of(row);
        // "unknown" can mean that the solver ran out of wall-clock time on a
        // busy machine. The expectation stands: ask once more, with longer.
        if !holds(&statuses) && statuses.iter().any(|s| s == "unknown") {
            let (_, out) = zoni(&["prove", "--json", "--timeout", PATIENT, "--function", f, &rel]);
            let again: Option<serde_json::Value> = out.lines().filter_map(|l| serde_json::from_str(l).ok()).find(|r: &serde_json::Value| r["function"] == f);
            statuses = statuses_of(&again.unwrap_or_else(|| panic!("{rel}: no `{f}` in {out}")));
        }
        assert!(holds(&statuses), "{rel}: `{f}` should be {want}, got {statuses:?}");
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
    // TypeScript measures (journal E32): `number` clauses, proved to be
    // natural numbers where they must decrease, never assumed to be.
    let (ok, text) = zoni(&["build", "--strict", "--evidence", ev.to_str().unwrap(), "tests/strict/ts_terminates.ts", "-o", exe.to_str().unwrap()]);
    assert!(ok && text.contains("strict: every requested guarantee is established"), "{text}");
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ev).unwrap()).unwrap();
    let fns = doc["functions"].as_array().unwrap();
    assert_eq!(fns.len(), 9, "{doc}");
    for f in fns {
        assert_eq!(f["termination"]["status"], "proved", "{f}");
        assert_eq!(f["termination"]["stated"], true, "{f}");
        // Only for calls that meet the `requires`: `countdownFloor(Infinity)`
        // runs forever, in Node too.
        assert!(f["termination"]["means"].as_str().unwrap().starts_with("every call that meets the function's `requires`"), "{f}");
        assert_eq!(f["termination"]["by"], "Z3 proved every `decreases` measure it relies on, and every callee terminates", "{f}");
    }
    let (ok, text) = zoni(&["build", "--strict", "tests/strict/ts_terminates_fails.ts", "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    let integer = "termination not established: refuted: the `decreases` measure is an integer where it must decrease";
    for want in [
        "`noProgress`: termination not established: refuted: the loop's `decreases` measure is non-negative and decreases".to_string(),
        "`offByOne`: termination not established: refuted: the loop's `decreases` measure is non-negative and decreases".to_string(),
        format!("`halfSteps`: {integer}"),
        format!("`infiniteBound`: {integer}"),
        format!("`nanBound`: {integer}"),
        format!("`halved`: {integer}"),
        format!("`down`: {integer}"),
        "7 requested guarantee(s) not established".to_string(),
    ] {
        assert!(text.contains(&want), "missing {want:?} in\n{text}");
    }
    // Number lowering drops measures (termination is proved on the
    // source's Core), and the lowered Core, clones included, is well-formed.
    let (ok, core) = zoni(&["core", "--lower", "tests/strict/ts_terminates.ts"]);
    assert!(ok && !core.contains("decreases") && core.contains("fn indexOf.guarded("), "{core}");
    // The interpreter checks a `number` measure by its IEEE value: past
    // 2^53 it rounds, and the measure stops decreasing.
    let (ok, text) = zoni(&["run", "--contracts", "tests/soundness/ts_measures.ts", "rounding", "hex:000000"]);
    assert!(!ok && text.contains("termination measure did not decrease in `rounding`"), "{text}");
    let (ok, text) = zoni(&["run", "--contracts", "tests/soundness/ts_measures.ts", "exactSteps", "hex:000000"]);
    assert!(ok && text.trim() == "3", "{text}");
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

/// Calls in termination measures and contract clauses (journal E32 review):
/// a measure is evaluated only under `--contracts`, a call made while a
/// clause or a measure is evaluated checks no measure, and running out of
/// steps or call depth is reported as that, never as a measure that did not
/// decrease. Nothing here may hang or overflow the native stack.
#[test]
fn measure_calls() {
    let ts = "tests/soundness/ts_measure_calls.ts";
    let run = |args: &[&str]| {
        let (ok, text) = zoni(args);
        assert!(!text.contains("overflow"), "{args:?}: {text}");
        (ok, text.trim().to_string())
    };
    // Without `--contracts` the measure, which calls a function that never
    // returns, is not evaluated.
    let (ok, text) = run(&["run", ts, "h", "1"]);
    assert!(ok && text == "0", "{text}");
    let (ok, text) = run(&["run", ts, "deepMeasure", "1"]);
    assert!(ok && text == "0", "{text}");
    for (f, arg, want) in [
        ("isEven", "10", "true"),
        ("evenEnsures", "12", "true"),
        ("loopCallsSelf", "3", "0"),
    ] {
        let (ok, text) = run(&["run", "--contracts", ts, f, arg]);
        assert!(ok && text == want, "{f}: {text}");
    }
    for (file, f, want) in [
        (ts, "cycleMeasure", "trap: termination measure did not decrease in `cycleMeasure`"),
        ("tests/soundness/measure_calls.zn", "r3", "trap: termination measure did not decrease in `r3`"),
        (ts, "selfEnsures", "trap: call depth limit exceeded in `selfEnsures`"),
        (ts, "deepMeasure", "trap: call depth limit exceeded in `deep`"),
    ] {
        let (ok, text) = run(&["run", "--contracts", file, f, "5"]);
        assert!(!ok && text.starts_with(want), "{f}: {text}");
    }
    if z3().is_none() || !have("clang") {
        eprintln!("skipping the strict build: needs z3 and clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-measure-calls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("prog");
    let (ok, text) = run(&["build", "--strict", ts, "-o", exe.to_str().unwrap()]);
    assert!(!ok && !exe.exists(), "{text}");
    for want in [
        "`cycleMeasure`: termination not established: refuted",
        "`evenEnsures`: contract unknown",
        "`selfEnsures`: contract unknown",
        "requested guarantee(s) not established",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    // Failures are listed indented, under the error line.
    for f in ["`h`", "`isEven`", "`loopCallsSelf`", "`deepMeasure`"] {
        assert!(!text.lines().any(|l| l.starts_with(&format!("  {f}:"))), "{f} should be established:\n{text}");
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

/// Writes at the boundary (journal E35): made in place, also where arguments
/// overlap, and refused for shared memory, which is copied for a call.
#[test]
fn addon_writes() {
    if !have("clang") || !have("node") {
        eprintln!("skipping: needs clang and node");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-addon-writes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("writes.node");
    let (ok, text) = zoni(&["build", "--target", "node", "tests/addon/writes.ts", "-o", lib.to_str().unwrap()]);
    assert!(ok, "{text}");
    let mut hosts = vec!["node"];
    if have("bun") {
        hosts.push("bun");
    }
    for host in hosts {
        let out = Command::new("timeout").arg("60").arg(host).arg(root().join("tests/addon/writes.cjs")).arg(&lib).output().unwrap();
        assert!(out.status.success(), "{host}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n", "{host}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Trap proofs read a counter that cannot be shown to stay an exact integer
/// as an unknown double (journal E36): that proves the code that does not
/// depend on it, all of the helper-based JSON validator included, and
/// nothing that does.
#[test]
fn counters_read_as_doubles() {
    if z3().is_none() || !have("clang") {
        eprintln!("skipping: needs z3 and clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-counters-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("counters");
    let omitted = |text: &str, f: &str| text.contains(&format!("`{f}`: Z3 proved the lowered code free of traps"));
    let (ok, text) = zoni(&["build", "tests/conformance/zn_double_counters.zn", "-o", exe.to_str().unwrap()]);
    assert!(ok && omitted(&text, "harmless"), "{text}");
    for f in ["casted", "indexed", "absorbed"] {
        assert!(!omitted(&text, f), "{text}");
    }
    // `prove --lowered` goes on after the first failure and a build does not:
    // both must still decide the same way, and the output names the reading.
    assert!(omitted(&text, "gap"), "{text}");
    let (ok, text) = zoni(&["prove", "--lowered", "--function", "gap", "tests/conformance/zn_double_counters.zn"]);
    assert!(ok && text.contains("reading loop-carried numbers as unknown doubles"), "{text}");
    for (args, trap) in [
        (["casted", "hex:0102", "200.0"], "does not fit"),
        (["indexed", "hex:010203", "3.0"], "out of bounds"),
        (["absorbed", "hex:01", "1e300"], "out of bounds"),
    ] {
        let out = Command::new(&exe).args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        assert!(text.contains(trap), "{args:?}: {text}");
    }
    let (ok, text) = zoni(&["build", "bench/params/helpers.ts", "-o", exe.to_str().unwrap()]);
    assert!(ok, "{text}");
    for f in ["skipWs", "utf8Length", "scanString", "scanNumber", "scanKey", "scan", "validateJson", "jsonDepth", "jsonValues"] {
        assert!(omitted(&text, f), "`{f}` keeps its checks: {text}");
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
        // A specialized parameter's `requires` is restated (journal E31).
        ("tests/rattle/ts_contracts.ts", "`byteClass`: Rattle proved 1 ensures clause(s) about the compiled code, for every call that returns; only for the module's own calls"),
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
    // Rattle proves a specialized function's contract assuming the ranges
    // number lowering stated, and does not check callers. A strict build
    // counts it only where Z3 proves every call meets them (journal E31,
    // review 14): `classAfterStated`'s range is known only to the analysis
    // (the calls to `skipStated` are modular). `classAfterSpaces`'s range
    // was too, until Z3 saw `skip`'s loop exit after the inlined call
    // (journal E34).
    let ev = out_dir.join("ranges.json");
    let out = Command::new(env!("CARGO_BIN_EXE_zoni"))
        .current_dir(root())
        .args(["build", "--backend", "rattle", "--proved", "--strict", "--evidence"])
        .arg(&ev)
        .args(["tests/rattle/ts_ranges.ts", "-o"])
        .arg(out_dir.join("ranges"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && text.contains("2 requested guarantee(s) not established"), "{text}");
    assert!(text.contains("`classAfterStated`: contract weakened in the compiled code") && text.contains("which are not established: Z3 does not establish them at the calls in `anyHighStated`"), "{text}");
    assert!(text.contains("`skipStated`: contract weakened in the compiled code"), "{text}");
    assert!(!text.contains("`classAfterSpaces`: contract weakened"), "{text}");
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ev).unwrap()).unwrap();
    let status = |f: &str| doc["functions"].as_array().unwrap().iter().find(|x| x["name"] == f).unwrap()["compiled_code_contract"]["status"].as_str().unwrap().to_string();
    assert_eq!(status("classAfterStated"), "partly proved");
    assert_eq!(status("skipStated"), "partly proved");
    assert_eq!(status("classAfterSpaces"), "proved");
    assert_eq!(status("classAt"), "proved");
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

    // Writes to a byte array are what such a function does (journal E35).
    let (ok, text) = zoni(&["challenge", "tests/challenge/weak_write.ts"]);
    assert!(!ok && text.contains("SURVIVED    [missing-mutation] drops the write `out[1] = 7`"), "{text}");
    assert!(!text.contains("SURVIVED    [missing-mutation] drops the write `out[0] = 3`"), "{text}");
    let (ok, text) = zoni(&["challenge", "tests/challenge/strong_write.ts"]);
    assert!(ok && text.contains(" 0 survived"), "{text}");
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

/// `zoni` run in `dir` with extra environment variables.
fn zoni_in(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> (bool, String) {
    let mut cmd = Command::new(zoni_bin());
    cmd.args(args).current_dir(dir);
    if let Some(z) = z3() {
        cmd.env("ZONI_Z3", z);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

/// Generated intermediates never replace a user's file (journal E33).
/// `zoni build` used to write `foo.c` (C backend, executable or addon),
/// `foo.rs` (`--backend rust`) or `foo.rt` (`--backend rattle`) next to the
/// output and delete it afterwards, and a failed `--strict` build deleted
/// `foo.c` even when it never wrote one. Now intermediates go to a private
/// temporary directory, which is removed, and `--emit-c` never replaces a
/// file that zoni did not generate.
#[test]
fn build_keeps_user_files() {
    if !have("clang") {
        eprintln!("skipping: needs clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-user-files-{}", std::process::id()));
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::copy(root().join("examples/binary/sniff.ts"), dir.join("foo.ts")).unwrap();
    std::fs::copy(root().join("tests/strict/fails.zn"), dir.join("foo.zn")).unwrap();
    let mine: Vec<(&str, &str)> = vec![("foo.c", "int mine(void) { return 1; }\n"), ("foo.rs", "fn mine() {}\n"), ("foo.rt", "// mine\n"), ("foo.bodies", "mine\n"), ("foo.object", "mine\n"), ("foo.link", "mine\n")];
    for (f, text) in &mine {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let env = [("TMPDIR", tmp.as_path())];
    let mut builds: Vec<Vec<&str>> = vec![vec!["build", "foo.ts"], vec!["build", "--target", "node", "foo.ts"], vec!["build", "--no-trap-proofs", "foo.ts"]];
    if have("rustc") {
        builds.push(vec!["build", "--backend", "rust", "foo.ts"]);
    }
    if std::env::var_os("ZONI_RATTLE").is_some() {
        builds.push(vec!["build", "--backend", "rattle", "foo.ts"]);
    }
    for args in &builds {
        let (ok, text) = zoni_in(&dir, args, &env);
        assert!(ok, "{args:?}: {text}");
    }
    assert!(dir.join("foo").exists() && dir.join("foo.node").exists() && dir.join("foo.d.ts").exists());
    // A strict build that fails removes its own outputs only.
    if z3().is_some() {
        let (ok, text) = zoni_in(&dir, &["build", "--strict", "foo.zn"], &env);
        assert!(!ok && text.contains("strict build failed"), "{text}");
        assert!(!dir.join("foo").exists(), "the failed strict build left its executable");
    }
    // `--emit-c` does not replace the user's file, and fails before writing anything.
    let _ = std::fs::remove_file(dir.join("foo"));
    let (ok, text) = zoni_in(&dir, &["build", "--emit-c", "foo.ts"], &env);
    assert!(!ok && text.contains("foo.c exists and was not generated by zoni"), "{text}");
    assert!(!dir.join("foo").exists(), "built despite refusing to write foo.c");
    if have("rustc") {
        let (ok, text) = zoni_in(&dir, &["build", "--emit-c", "--backend", "rust", "foo.ts"], &env);
        assert!(!ok && text.contains("foo.rs exists and was not generated by zoni"), "{text}");
    }
    for (f, text) in &mine {
        assert_eq!(&std::fs::read_to_string(dir.join(f)).unwrap(), text, "{f} was changed");
    }
    // A file zoni generated is replaced, and kept with `--emit-c`.
    let (ok, text) = zoni_in(&dir, &["build", "--emit-c", "foo.ts", "-o", "bar"], &env);
    assert!(ok && std::fs::read_to_string(dir.join("bar.c")).unwrap().starts_with("/* Generated by zoni from foo.ts"), "{text}");
    let (ok, text) = zoni_in(&dir, &["build", "--emit-c", "foo.ts", "-o", "bar"], &env);
    assert!(ok, "rebuilding over a generated bar.c: {text}");
    // Never over the source.
    let (ok, text) = zoni_in(&dir, &["build", "foo.ts", "-o", "foo.ts"], &env);
    assert!(!ok && text.contains("the source and the output are the same file"), "{text}");
    assert_eq!(std::fs::read(dir.join("foo.ts")).unwrap(), std::fs::read(root().join("examples/binary/sniff.ts")).unwrap());
    // Every private build directory was removed.
    let left: Vec<_> = std::fs::read_dir(&tmp).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(left.is_empty(), "left in TMPDIR: {left:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same source and flags give byte-identical executables and addons
/// (journal E33), wherever the output goes, whatever it is called, and from
/// whichever directory zoni runs. The trap proofs that decide which checks
/// are omitted run under a fixed Z3 resource budget, not a timeout, so
/// machine load does not change them.
#[test]
fn builds_are_deterministic() {
    if !have("clang") {
        eprintln!("skipping: needs clang");
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-deterministic-{}", std::process::id()));
    let (a, b) = (dir.join("a"), dir.join("b/c"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let json = root().join("examples/json/json.ts");
    let json_abs = json.canonicalize().unwrap();
    let mut pairs: Vec<(&str, Vec<&str>, &Path)> = vec![("exe", vec![], &json), ("node", vec!["--target", "node"], &json)];
    let sniff = root().join("examples/binary/sniff.ts");
    if have("rustc") {
        pairs.push(("rust", vec!["--backend", "rust"], &sniff));
    }
    for (label, flags, src) in &pairs {
        let src_abs = src.canonicalize().unwrap();
        let rel = src.strip_prefix(root()).unwrap().to_str().unwrap().to_string();
        let ext = if *label == "node" { ".node" } else { "" };
        let first = a.join(format!("first{ext}"));
        let second = b.join(format!("second{ext}"));
        let mut args1 = vec!["build"];
        args1.extend(flags.iter().copied());
        let mut args2 = args1.clone();
        args1.extend([rel.as_str(), "-o", first.to_str().unwrap()]);
        args2.extend([src_abs.to_str().unwrap(), "-o", second.to_str().unwrap()]);
        let (ok, text) = zoni_in(&root(), &args1, &[]);
        assert!(ok, "{label}: {text}");
        let (ok, text) = zoni_in(&b, &args2, &[]);
        assert!(ok, "{label}: {text}");
        let (x, y) = (std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap());
        assert!(x == y, "{label}: {} and {} differ", first.display(), second.display());
        if *label == "node" {
            // The declarations differ only in the source path they name.
            let strip = |p: &Path| std::fs::read_to_string(p).unwrap().lines().skip(1).collect::<Vec<_>>().join("\n");
            assert_eq!(strip(&first.with_extension("d.ts")), strip(&second.with_extension("d.ts")));
        }
    }
    let _ = json_abs;
    let _ = std::fs::remove_dir_all(&dir);
}

/// `zoni.toml` (docs/PROJECT.md): found from a subdirectory, unknown keys
/// rejected, and a requested guarantee never dropped by a flag without
/// `--allow-weaker`.
#[test]
fn project_file_rules() {
    let dir = std::env::temp_dir().join(format!("zoni-project-{}", std::process::id()));
    let sub = dir.join("src/deeper");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::copy(root().join("examples/binary/sniff.ts"), dir.join("src/sniff.ts")).unwrap();
    let toml = dir.join("zoni.toml");
    // No zoni.toml anywhere above a fresh directory under the system's
    // temporary directory is assumed; if there is one, this part is skipped.
    let (ok, text) = zoni_in(&sub, &["build"], &[]);
    if !std::env::temp_dir().ancestors().any(|d| d.join("zoni.toml").exists()) {
        assert!(!ok && text.contains("no zoni.toml"), "{text}");
    }
    for (body, want) in [
        ("[[build]]\nsource = \"src/sniff.ts\"\noutput = \"out/sniff\"\nverified = true\n", "unknown field `verified`"),
        ("[[build]]\nsource = \"src/sniff.ts\"\noutput = \"out/sniff\"\nstrict = 1\n", "invalid type"),
        ("[build]\nsource = \"src/sniff.ts\"\n", "invalid type"),
        ("[[build]]\nsource = \"src/sniff.ts\"\noutput = \"out/sniff\"\nproved = true\n", "needs `backend = \"rattle\"`"),
    ] {
        std::fs::write(&toml, body).unwrap();
        let (ok, text) = zoni_in(&sub, &["build"], &[]);
        assert!(!ok && text.contains(want), "{body}: {text}");
        assert!(!dir.join("out").exists());
    }
    std::fs::write(
        &toml,
        "[[build]]\nname = \"exe\"\nsource = \"src/sniff.ts\"\noutput = \"out/sniff\"\nstrict = true\n\n[[build]]\nname = \"proved\"\nsource = \"src/sniff.ts\"\noutput = \"out/sniff-proved\"\nbackend = \"rattle\"\nproved = true\n",
    )
    .unwrap();
    for (args, want) in [
        (vec!["build", "--no-strict"], "asks build `exe` for `strict = true` (by --no-strict)"),
        (vec!["build", "--name", "proved", "--backend", "c"], "asks build `proved` for `proved = true` (by --backend c)"),
        (vec!["build", "--name", "nope"], "no build named `nope` (it has exe, proved)"),
        (vec!["build", "-o", "x"], "-o names one file"),
        (vec!["build", "--evidence", "x.json"], "--evidence names one file"),
        (vec!["build", "--name", "exe", "--strict", "--no-strict"], "cannot be used with"),
    ] {
        let (ok, text) = zoni_in(&sub, &args, &[]);
        assert!(!ok && text.contains(want), "{args:?}: {text}");
        assert!(!dir.join("out").exists(), "{args:?} built something");
    }
    let (ok, text) = zoni_in(&dir, &["build", "src/sniff.ts", "--allow-weaker"], &[]);
    assert!(!ok && text.contains("cannot be given with FILE"), "{text}");
    if !have("clang") {
        eprintln!("skipping the builds: needs clang");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    // The override, reported; paths relative to zoni.toml, not to the
    // directory zoni runs in.
    let (ok, text) = zoni_in(&sub, &["build", "--name", "exe", "--no-strict", "--allow-weaker"], &[]);
    assert!(ok && text.contains("warning: building `exe` without the `strict = true`") && !text.contains("strict: every"), "{text}");
    assert!(dir.join("out/sniff").exists(), "{text}");
    if z3().is_some() {
        // As the file says: strict.
        let (ok, text) = zoni_in(&sub, &["build", "--name", "exe"], &[]);
        assert!(ok && text.contains("strict: every requested guarantee is established"), "{text}");
        // A flag that keeps the guarantees overrides the file.
        let (ok, text) = zoni_in(&sub, &["build", "--name", "exe", "-o", "here", "--evidence", "ev.json"], &[]);
        assert!(ok && sub.join("here").exists() && sub.join("ev.json").exists(), "{text}");
        let ev: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(sub.join("ev.json")).unwrap()).unwrap();
        assert_eq!(ev["strict"], true, "{ev}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The end-to-end demo (examples/addon-app, journal E33): `zoni build` with
/// no FILE, run in a subdirectory, finds the app's zoni.toml and builds the
/// addon (and an executable) from examples/json/json.ts. The app then runs
/// under Node, and Bun if installed: the addon and the pure TypeScript
/// fallback agree on every case of the JSON corpus and on the sample files,
/// and the app falls back to the TypeScript when the addon is absent.
#[test]
fn addon_app() {
    for tool in ["clang", "node", "bun"] {
        if !have(tool) {
            missing_tool(tool, if tool == "bun" { "the app, compare.ts and the fallback under Bun" } else { "the whole demo" });
        }
    }
    if z3().is_none() {
        missing_tool("z3", "the strict builds zoni.toml asks for (built with --no-strict --allow-weaker instead)");
    }
    if !have("clang") || !have("node") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("zoni-addon-app-{}", std::process::id()));
    let app = dir.join("examples/addon-app");
    copy_dir(&root().join("examples/addon-app"), &app);
    let _ = std::fs::remove_dir_all(app.join("build"));
    std::fs::create_dir_all(dir.join("examples/json")).unwrap();
    for f in ["json.ts", "corpus.tsv"] {
        std::fs::copy(root().join("examples/json").join(f), dir.join("examples/json").join(f)).unwrap();
    }
    // zoni.toml asks for strict builds, which need Z3. Without it, the
    // override is explicit (and reported).
    let mut args = vec!["build"];
    if z3().is_none() {
        args.extend(["--no-strict", "--allow-weaker"]);
    }
    let (ok, text) = zoni_in(&app.join("samples"), &args, &[]);
    assert!(ok && text.contains("building `addon`") && text.contains("building `cli`"), "{text}");
    if z3().is_some() {
        assert_eq!(text.matches("strict: every requested guarantee is established").count(), 2, "{text}");
        assert!(app.join("build/json.evidence.json").exists());
    }
    for f in ["json.node", "json.d.ts", "json"] {
        assert!(app.join("build").join(f).exists(), "no build/{f}: {text}");
    }
    assert!(!app.join("build/json.c").exists(), "an intermediate next to the output");
    let samples: Vec<String> = {
        let mut v: Vec<String> = std::fs::read_dir(app.join("samples")).unwrap().map(|e| format!("samples/{}", e.unwrap().file_name().to_string_lossy())).collect();
        v.sort();
        v
    };
    let expected = "invalid           samples/bom.json\nvalid    depth 256 samples/deepest.json\ninvalid           samples/latin1.json\nvalid    depth 2   samples/manifest.json\nvalid    depth 4   samples/orders.json\ninvalid           samples/too-deep.json\ninvalid           samples/trailing-comma.json\ninvalid           samples/unterminated.json\n";
    let run = |host: &str, script: &str, args: &[String], engine: Option<&str>| {
        let mut cmd = Command::new(host);
        cmd.arg(script).args(args).current_dir(&app);
        if let Some(e) = engine {
            cmd.env("ZONI_ENGINE", e);
        }
        let out = cmd.output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let mut hosts = vec!["node"];
    if have("bun") {
        hosts.push("bun");
    }
    for host in &hosts {
        let (code, out, err) = run(host, "compare.ts", &samples, None);
        assert!(code == Some(0) && out.contains("agree on every one"), "{host} compare.ts: {out}{err}");
        assert!(out.starts_with("9578 cases (883 valid texts in the corpus)"), "{host}: {out}");
        for engine in ["native", "typescript"] {
            let (code, out, err) = run(host, "app.ts", &samples, Some(engine));
            assert_eq!(code, Some(1), "{host} {engine}: {err}");
            assert_eq!(out, expected, "{host} {engine}");
            assert!(err.starts_with(&format!("{engine}: 8 file(s), 3 valid, 5 invalid")), "{host} {engine}: {err}");
        }
        let (code, out, err) = run(host, "app.ts", &["samples/orders.json".to_string()], None);
        assert!(code == Some(0) && out == "valid    depth 4   samples/orders.json\n" && err.starts_with("native:"), "{host}: {out}{err}");
    }
    // The executable from the same zoni.toml.
    let out = Command::new(app.join("build/json")).args(["jsonDepth", "@samples/orders.json"]).current_dir(&app).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "4");
    // Without the addon, the app runs the TypeScript, and `native` is an error.
    std::fs::rename(app.join("build/json.node"), app.join("build/moved.node")).unwrap();
    for host in &hosts {
        let (code, out, err) = run(host, "app.ts", &samples, None);
        assert!(code == Some(1) && out == expected && err.starts_with("typescript:"), "{host}: {out}{err}");
        let (code, _, err) = run(host, "app.ts", &samples, Some("native"));
        assert!(code != Some(0) && code != Some(1) && err.contains("no addon at"), "{host}: {err}");
        let (code, _, err) = run(host, "compare.ts", &[], None);
        assert!(code == Some(2) && err.contains("no addon at"), "{host}: {err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fresh directory for one test, with `tests/strict/passes.zn` as `p.zn`
/// and `examples/binary/sniff.ts` as `s.ts`.
fn review_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zoni-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("tests/strict/passes.zn"), dir.join("p.zn")).unwrap();
    std::fs::copy(root().join("examples/binary/sniff.ts"), dir.join("s.ts")).unwrap();
    dir
}

/// Review of E33, D1 and D2: the evidence can be neither the output nor the
/// source, however it is spelled and through a hard link, from the command
/// line and from zoni.toml; and `-o` is never a hard link of the source.
#[test]
fn evidence_is_neither_output_nor_source() {
    if !have("clang") {
        eprintln!("skipping: needs clang");
        return;
    }
    let dir = review_dir("evidence-paths");
    let src = std::fs::read(dir.join("p.zn")).unwrap();
    // D1: `./out` is `out`, which does not exist yet.
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "out", "--evidence", "./out", "--strict"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    assert!(!dir.join("out").exists(), "{text}");
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "b/../out", "--evidence", "out"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    // D2: a hard link of the source.
    std::fs::hard_link(dir.join("p.zn"), dir.join("hl.zn")).unwrap();
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "o7", "--evidence", "hl.zn"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    for backend in ["c", "rust", "rattle"] {
        let (ok, text) = zoni_in(&dir, &["build", "p.zn", "--backend", backend, "-o", "hl.zn"], &[]);
        assert!(!ok && text.contains("are the same file"), "{backend}: {text}");
    }
    assert_eq!(std::fs::read(dir.join("p.zn")).unwrap(), src, "the source was changed");
    // From zoni.toml.
    std::fs::write(dir.join("zoni.toml"), "[[build]]\nsource = \"p.zn\"\noutput = \"build/p\"\nevidence = \"./build/p\"\nstrict = true\n").unwrap();
    let (ok, text) = zoni_in(&dir, &["build"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    assert!(!dir.join("build/p").exists());
    // The evidence replaces a link's directory entry, not the file behind it.
    std::fs::write(dir.join("other.json"), "keep").unwrap();
    std::os::unix::fs::symlink(dir.join("other.json"), dir.join("ev.json")).unwrap();
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "o8", "--evidence", "ev.json"], &[]);
    assert!(ok, "{text}");
    assert_eq!(std::fs::read_to_string(dir.join("other.json")).unwrap(), "keep");
    assert!(std::fs::read_to_string(dir.join("ev.json")).unwrap().contains("zoni_build_evidence"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of E33, D3: the emitted source is never the output (nor the
/// source or the evidence).
#[test]
fn emitted_source_is_not_the_output() {
    if !have("clang") {
        eprintln!("skipping: needs clang");
        return;
    }
    let dir = review_dir("emit-output");
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "prog.c", "--emit-c"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    assert!(!dir.join("prog.c").exists());
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "prog", "--emit-c", "--evidence", "prog.c"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    if have("rustc") {
        let (ok, text) = zoni_in(&dir, &["build", "p.zn", "--backend", "rust", "-o", "x.rs", "--emit-c"], &[]);
        assert!(!ok && text.contains("are the same file"), "{text}");
        assert!(!dir.join("x.rs").exists());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of E33, D4: in zoni.toml, no two builds write the same file
/// (outputs, evidence, declarations, emitted sources), however spelled, and
/// none writes a source. A loose build could replace a strict one's output.
#[test]
fn project_builds_write_distinct_files() {
    let dir = review_dir("project-distinct");
    for (body, want) in [
        ("[[build]]\nname = \"strict\"\nsource = \"p.zn\"\noutput = \"b/p\"\nstrict = true\n[[build]]\nname = \"loose\"\nsource = \"p.zn\"\noutput = \"./b/p\"\n", "are the same file"),
        ("[[build]]\nname = \"one\"\nsource = \"p.zn\"\noutput = \"b/p\"\n[[build]]\nname = \"two\"\nsource = \"p.zn\"\noutput = \"b/q\"\nevidence = \"b/../b/p\"\n", "are the same file"),
        ("[[build]]\nname = \"addon\"\nsource = \"s.ts\"\noutput = \"b/s.node\"\ntarget = \"node\"\n[[build]]\nname = \"exe\"\nsource = \"p.zn\"\noutput = \"b/s.d.ts\"\n", "are the same file"),
        ("[[build]]\nname = \"one\"\nsource = \"p.zn\"\noutput = \"b/p\"\n[[build]]\nname = \"two\"\nsource = \"s.ts\"\noutput = \"./p.zn\"\n", "is build `one`'s source"),
    ] {
        std::fs::write(dir.join("zoni.toml"), body).unwrap();
        let (ok, text) = zoni_in(&dir, &["build"], &[]);
        assert!(!ok && text.contains(want), "{body}\n{text}");
        assert!(!dir.join("b").exists(), "{body}: built something");
    }
    // Emitted sources across builds: `b/p` and `b/p.node` both emit `b/p.c`.
    std::fs::write(dir.join("zoni.toml"), "[[build]]\nname = \"exe\"\nsource = \"p.zn\"\noutput = \"b/p\"\n[[build]]\nname = \"addon\"\nsource = \"s.ts\"\noutput = \"b/p.node\"\ntarget = \"node\"\n").unwrap();
    let (ok, text) = zoni_in(&dir, &["build", "--emit-c"], &[]);
    assert!(!ok && text.contains("are the same file"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of E33, D5: `--proved` (or `proved = true`) without the Rattle
/// backend is an error, not silently a C build.
#[test]
fn proved_needs_the_rattle_backend() {
    let dir = review_dir("proved-backend");
    for args in [vec!["build", "p.zn", "--proved", "--strict", "-o", "x"], vec!["build", "p.zn", "--proved", "--backend", "rust", "-o", "x"]] {
        let (ok, text) = zoni_in(&dir, &args, &[]);
        assert!(!ok && text.contains("`--proved` needs `--backend rattle`"), "{args:?}: {text}");
    }
    std::fs::write(dir.join("zoni.toml"), "[[build]]\nsource = \"p.zn\"\noutput = \"b/p\"\n").unwrap();
    let (ok, text) = zoni_in(&dir, &["build", "--proved"], &[]);
    assert!(!ok && text.contains("`--proved` needs `--backend rattle`"), "{text}");
    assert!(!dir.join("x").exists() && !dir.join("b/p").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of E33, D6: a build interrupted by SIGINT or SIGTERM while the C
/// compiler runs removes its private directory, and still ends by the signal.
#[test]
fn interrupted_build_removes_its_directory() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    unsafe extern "C" {
        fn signal(sig: std::os::raw::c_int, handler: usize) -> usize;
    }
    let dir = review_dir("interrupt");
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    // A "C compiler" that takes its time.
    let cc = dir.join("slow-cc");
    std::fs::write(&cc, "#!/bin/sh\nsleep 5\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&cc, std::fs::Permissions::from_mode(0o755)).unwrap();
    for sig in ["INT", "TERM"] {
        let mut cmd = Command::new(zoni_bin());
        // A shell's background job ignores SIGINT, and so does what it
        // starts; zoni then rightly ignores it too. The test is about a
        // signal with its default action (0, SIG_DFL).
        // SAFETY: `signal` is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                signal(2, 0);
                signal(15, 0);
                Ok(())
            });
        }
        let mut child = cmd
            .args(["build", "--no-trap-proofs", "s.ts", "-o", "s", "--cc"])
            .arg(&cc)
            .current_dir(&dir)
            .env("TMPDIR", &tmp)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // Wait until the C is in the private directory.
        let start = std::time::Instant::now();
        loop {
            let ready = std::fs::read_dir(&tmp).unwrap().flatten().any(|e| e.path().join("zoni_native.c").exists());
            if ready {
                break;
            }
            assert!(start.elapsed().as_secs() < 60, "no build directory appeared");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let ok = Command::new("kill").args([format!("-{sig}"), child.id().to_string()]).status().unwrap().success();
        assert!(ok);
        let status = child.wait().unwrap();
        let want = if sig == "INT" { 2 } else { 15 };
        assert_eq!(status.signal(), Some(want), "{sig}: {status}");
        let left: Vec<_> = std::fs::read_dir(&tmp).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(left.is_empty(), "SIG{sig} left {left:?} in TMPDIR");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of E33, D7: `--emit-c` never writes through a symlink, and a
/// failed strict build removes only files it wrote.
#[test]
fn emit_c_does_not_follow_symlinks() {
    if !have("clang") {
        eprintln!("skipping: needs clang");
        return;
    }
    let dir = review_dir("emit-symlink");
    let generated = "/* Generated by zoni from somewhere. Do not edit. */\nint theirs;\n";
    std::fs::write(dir.join("target.c"), generated).unwrap();
    std::os::unix::fs::symlink(dir.join("target.c"), dir.join("out.c")).unwrap();
    let (ok, text) = zoni_in(&dir, &["build", "p.zn", "-o", "out", "--emit-c"], &[]);
    assert!(!ok && text.contains("symbolic link"), "{text}");
    assert_eq!(std::fs::read_to_string(dir.join("target.c")).unwrap(), generated);
    if z3().is_some() {
        std::fs::copy(root().join("tests/strict/fails.zn"), dir.join("f.zn")).unwrap();
        std::os::unix::fs::symlink(dir.join("target.c"), dir.join("f.c")).unwrap();
        let (ok, text) = zoni_in(&dir, &["build", "--strict", "--emit-c", "f.zn", "-o", "f"], &[]);
        assert!(!ok, "{text}");
        assert!(dir.join("f.c").symlink_metadata().is_ok(), "the user's symlink was removed: {text}");
        assert_eq!(std::fs::read_to_string(dir.join("target.c")).unwrap(), generated);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of E33, the other findings: the zoni.toml search stops at the
/// repository's root, the file used is named, `zoni build FILE` warns when
/// it ignores a strict project build, `--emit-c` with a proved Rattle build
/// is an error, `--opt` takes only optimization levels, and the evidence
/// records `cc` and `opt`.
#[test]
fn project_search_and_build_flags() {
    let dir = review_dir("project-search");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    // A zoni.toml above the repository, whose `cc` would run: never used.
    std::fs::write(dir.join("zoni.toml"), "[[build]]\nsource = \"p.zn\"\noutput = \"x\"\ncc = \"/bin/false\"\n").unwrap();
    let (ok, text) = zoni_in(&repo.join("src"), &["build"], &[]);
    assert!(!ok && text.contains("no FILE given, and no zoni.toml"), "{text}");
    std::fs::copy(dir.join("p.zn"), repo.join("p.zn")).unwrap();
    std::fs::write(repo.join("zoni.toml"), "[[build]]\nsource = \"p.zn\"\noutput = \"b/p\"\nstrict = true\n").unwrap();
    let (ok, text) = zoni_in(&repo.join("src"), &["build", "--name", "nope"], &[]);
    assert!(!ok && text.contains("using ../zoni.toml"), "{text}");
    let (ok, text) = zoni_in(&repo, &["build", "--emit-c", "--backend", "rattle", "--proved", "p.zn", "-o", "x"], &[]);
    assert!(!ok && text.contains("`--emit-c` is not supported with `--backend rattle --proved`"), "{text}");
    for opt in ["-Ofast", "-DZN_MAX_DEPTH=100000000", "-UZN_TLS"] {
        let (ok, text) = zoni_in(&repo, &["build", "p.zn", "-o", "x", &format!("--opt={opt}")], &[]);
        assert!(!ok && text.contains("is not one of"), "{opt}: {text}");
    }
    if !have("clang") {
        eprintln!("skipping the builds: needs clang");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let (ok, text) = zoni_in(&repo, &["build", "p.zn", "-o", "x", "--opt=-O1", "--evidence", "ev.json"], &[]);
    assert!(ok && text.contains("warning: zoni.toml builds p.zn (`p`) with strict = true, but `zoni build FILE` ignores zoni.toml"), "{text}");
    let ev: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(repo.join("ev.json")).unwrap()).unwrap();
    assert_eq!((ev["cc"].as_str(), ev["opt"].as_str()), (Some("clang"), Some("-O1")), "{ev}");
    let (ok, text) = zoni_in(&repo, &["build", "--strict", "p.zn", "-o", "x"], &[]);
    assert!(ok && !text.contains("ignores zoni.toml"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A tool a test needs is missing: say what was not checked where it shows
/// even for a passing test (straight to standard error, which the test
/// harness does not capture), and fail instead if ZONI_REQUIRE_ALL=1.
fn missing_tool(tool: &str, unchecked: &str) {
    use std::io::Write;
    assert!(std::env::var("ZONI_REQUIRE_ALL").as_deref() != Ok("1"), "{tool} is missing and ZONI_REQUIRE_ALL=1: {unchecked} would not be checked");
    let _ = writeln!(std::io::stderr(), "NOT CHECKED ({tool} is not installed): {unchecked}");
}
