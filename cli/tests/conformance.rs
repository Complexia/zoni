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
    for dir in ["tests/conformance", "examples/packet", "examples/http", "examples/http/tasks"] {
        for e in std::fs::read_dir(root().join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "ts") {
                out.push(p);
            }
        }
    }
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
        if p.extension().is_none_or(|x| x != "ts") {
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
