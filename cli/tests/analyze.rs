//! `zoni analyze`: the compatibility scoreboard over `tests/analyze`, and its
//! agreement with `zoni check` on the conformance and rejection suites.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn zoni(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_zoni"));
    c.current_dir(root()).args(args);
    c
}

fn run(c: &mut Command) -> String {
    let out = c.output().unwrap();
    assert!(out.status.success(), "zoni failed:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn analyze(args: &[&str]) -> Value {
    let mut a = vec!["analyze", "--json"];
    a.extend_from_slice(args);
    serde_json::from_str(&run(&mut zoni(&a))).unwrap()
}

fn by_name(d: &Value) -> BTreeMap<String, Value> {
    d["functions"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap().to_string(), f.clone())).collect()
}

fn reasons(f: &Value) -> Vec<String> {
    f["blockers"].as_array().unwrap().iter().map(|b| b["reason"].as_str().unwrap().to_string()).collect()
}

fn ranked<'a>(d: &'a Value, reason: &str) -> &'a Value {
    d["blockers"].as_array().unwrap().iter().find(|b| b["reason"] == reason).unwrap_or_else(|| panic!("no blocker `{reason}`"))
}

#[test]
fn scoreboard_of_the_fixtures() {
    let d = analyze(&["tests/analyze"]);
    let r = &d["roots"][0];
    assert_eq!(r["path"], "tests/analyze");
    assert_eq!(r["files"], 4, "eligible.ts, blocked.ts, broken.ts, lib/contract.ts");
    assert_eq!(r["skipped"]["declaration files"], 1);
    assert_eq!(r["skipped"]["test files"], 1);
    assert_eq!(r["skipped"]["test or fixture directories"], 1);
    assert_eq!(r["constructors_not_analyzed"], 1);
    let syntax = r["syntax_errors"].as_array().unwrap();
    assert_eq!(syntax.len(), 1);
    assert!(syntax[0].as_str().unwrap().starts_with("broken.ts:"), "{syntax:?}");

    let t = &d["totals"];
    assert_eq!(t["functions"], 24);
    assert_eq!(t["eligible"], 13);
    assert_eq!(t["lowered"], 13);
    assert_eq!(t["compiled"], 13);
    assert_eq!(t["with_contract"], 1);
    // Not attempted is not passing.
    assert!(t["built"].is_null() && t["verified"].is_null());
    assert!(d["stages"]["prove"].as_str().unwrap().starts_with("not attempted"));

    let fns = by_name(&d);
    let eligible: Vec<&str> = fns.iter().filter(|(_, f)| f["eligible"] == true).map(|(n, _)| n.as_str()).collect();
    assert_eq!(eligible, ["Bits.rotl", "abs", "capped", "clamp", "default", "double", "firstByte", "half", "orHalf", "plusOne", "readU16", "scaled", "sumTo"]);
    for n in &eligible {
        assert_eq!(fns[*n]["compiled"], true, "{n}");
        assert!(fns[*n]["blockers"].as_array().unwrap().is_empty());
    }
    assert_eq!(fns["double"]["kind"], "arrow function");
    assert_eq!(fns["sumTo"]["kind"], "function expression");
    assert_eq!(fns["Bits.rotl"]["kind"], "static method");
    assert_eq!(fns["Counter.increment"]["kind"], "method");
    // Return types inferred from the body (`plusOne`, `half`, `firstByte`),
    // a type argument on `Uint8Array` (`firstByte`) and a module-level
    // constant declared before the arrow that reads it (`capped`), a
    // default parameter (`scaled`) and an optional one (`orHalf`).
    assert_eq!(fns["half"]["kind"], "arrow function");
    assert!(!fns.contains_key("notACandidate") && !fns.contains_key("fromTest") && !fns.contains_key("broken"));

    // Every blocker of a function is reported, not only the first.
    assert_eq!(reasons(&fns["label"]), ["an optional parameter that is not a `number`", "a template string"]);
    assert_eq!(reasons(&fns["greet"]), ["the type `string`"]);
    assert_eq!(reasons(&fns["inferred"]), ["a return type that cannot be inferred within the subset"]);
    assert_eq!(fns["inferred"]["blockers"][0]["detail"], "boolean | undefined");
    assert_eq!(reasons(&fns["adder"]), ["a closure"]);
    // Its return type is not reported: it is unknown, since the value it
    // returns uses the rejected parameter.
    assert_eq!(reasons(&fns["typed"]), ["a function typed by its variable (`const f: T = (x) => …`)"]);
    assert_eq!(fns["typed"]["hidden_uses"], 2);
    assert_eq!(reasons(&fns["withDefault"]), ["a default parameter that is not a `number`"]);
    assert_eq!(reasons(&fns["useOutside"]), ["an imported name", "a module-level variable or constant"]);
    assert_eq!(fns["useOutside"]["blockers"][0]["detail"], "helper");
    assert!(reasons(&fns["Counter.increment"]).contains(&"`this`".to_string()));
    // A function declaration in a module that imports values: an import
    // cycle could call it before `STEP` is initialized.
    assert_eq!(reasons(&fns["earlyConst"]), ["a module-level constant that may be read before it is initialized"]);
    // Blocked only by a callee.
    assert!(reasons(&fns["viaCallee"]).is_empty());
    assert_eq!(fns["viaCallee"]["eligible"], false);
    assert_eq!(fns["viaCallee"]["blocked_via"], serde_json::json!(["inferred"]));
    assert_eq!(d["blocked_only_via_callees"], 1);

    // The ranking: `inferred` and its caller `viaCallee` are blocked by a
    // return type that cannot be inferred alone.
    let first = &d["blockers"][0];
    assert_eq!(first["reason"], "a return type that cannot be inferred within the subset");
    assert_eq!((first["blocks"].as_u64(), first["own"].as_u64(), first["only"].as_u64()), (Some(2), Some(1), Some(2)));
    assert_eq!(first["clean"], 2);
    let tpl = ranked(&d, "a template string");
    assert_eq!((tpl["blocks"].as_u64(), tpl["only"].as_u64()), (Some(1), Some(0)));
    // `greet` uses its rejected parameter: whatever blocks `name.length`
    // was not seen, so the function is not counted as clean.
    let string = ranked(&d, "the type `string`");
    assert_eq!((string["only"].as_u64(), string["clean"].as_u64()), (Some(1), Some(0)));
    assert_eq!(fns["greet"]["hidden_uses"], 1);
    assert_eq!(fns["inferred"]["hidden_uses"], 0);
    // The roadmap starts with the reason that unlocks the most.
    assert_eq!(d["roadmap"][0]["reason"], "a return type that cannot be inferred within the subset");
    assert_eq!(d["roadmap"][0]["eligible"], 15);
    assert_eq!(d["codes"][0]["code"], "ZT0101");
}

#[test]
fn output_is_deterministic() {
    for args in [&["analyze", "--json", "tests/analyze"][..], &["analyze", "--functions", "tests/analyze", "tests/conformance"][..]] {
        let a = run(&mut zoni(args));
        let b = run(&mut zoni(args));
        assert_eq!(a, b);
    }
}

#[test]
fn include_flags() {
    let d = analyze(&["--include-tests", "--include-dts", "tests/analyze"]);
    assert_eq!(d["roots"][0]["files"], 7);
    // The declaration file has no bodies.
    assert_eq!(d["totals"]["functions"], 26);
    let fns = by_name(&d);
    assert_eq!(fns["fromTest"]["eligible"], true);
    assert_eq!(fns["fromFixture"]["eligible"], true);
}

#[test]
fn prove_without_z3_is_not_attempted() {
    let mut c = zoni(&["analyze", "--json", "--prove", "tests/analyze"]);
    c.env_remove("ZONI_Z3").env("PATH", "");
    let d: Value = serde_json::from_str(&run(&mut c)).unwrap();
    assert!(d["stages"]["prove"].as_str().unwrap().starts_with("not attempted"));
    assert!(d["totals"]["verified"].is_null());
    assert!(by_name(&d)["abs"]["verified"].is_null());
}

#[test]
fn build_and_prove_when_available() {
    if Command::new("clang").arg("--version").output().is_ok_and(|o| o.status.success()) {
        let d = analyze(&["--build", "tests/analyze"]);
        assert_eq!(d["totals"]["built"], 13);
    }
    if std::env::var_os("ZONI_Z3").is_some() {
        let d = analyze(&["--prove", "tests/analyze"]);
        let fns = by_name(&d);
        assert_eq!(fns["abs"]["verified"], true);
        // Proved, but with no contract: not "verified".
        assert_eq!(fns["clamp"]["verified"], false);
        assert_eq!(d["totals"]["verified"], 1);
        // `clamp` has no obligations at all: proved, vacuously, which the
        // totals keep apart.
        assert_eq!(fns["clamp"]["obligations"], 0);
        assert_eq!(fns["abs"]["obligations"], 1);
        // `scaled` and `orHalf` each read an optional argument (`unwrap`
        // after `is_some`): one obligation, proved, and no contract.
        assert_eq!((fns["scaled"]["obligations"].as_u64(), fns["scaled"]["verified"].as_bool()), (Some(1), Some(false)));
        assert_eq!(fns["orHalf"]["obligations"], 1);
        assert_eq!(d["totals"]["proved_with_obligations"], 3);
    }
}

/// Every function of the conformance suite (all "use native") is eligible,
/// and each rejection test is rejected with its expected codes. `analyze`
/// treats every function as native, so `non_native_call.ts` is the exception.
#[test]
fn agrees_with_check() {
    for e in std::fs::read_dir(root().join("tests/conformance")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "ts") {
            continue;
        }
        let d = analyze(&[p.to_str().unwrap()]);
        assert_eq!(d["totals"]["functions"], d["totals"]["compiled"], "{}", p.display());
    }
    for e in std::fs::read_dir(root().join("tests/reject")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "ts") || p.ends_with("non_native_call.ts") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        let want: Vec<&str> = text.lines().filter_map(|l| l.trim().strip_prefix("// expect: ")).map(str::trim).collect();
        let d = analyze(&[p.to_str().unwrap()]);
        // A module-level early error rejects the whole file, as a syntax
        // error does: its functions are not counted.
        let syntax = d["roots"][0]["syntax_errors"].as_array().unwrap();
        if !syntax.is_empty() {
            assert_eq!(want, ["ZT0001"], "{}: {syntax:?}", p.display());
            assert_eq!(d["totals"]["functions"], 0, "{}", p.display());
            continue;
        }
        assert!(d["totals"]["eligible"].as_u64() < d["totals"]["functions"].as_u64(), "{}", p.display());
        let codes: Vec<String> = d["functions"].as_array().unwrap().iter().flat_map(|f| f["blockers"].as_array().unwrap().iter().map(|b| b["code"].as_str().unwrap().to_string())).collect();
        for w in want {
            assert!(codes.iter().any(|c| c == w), "{}: expected {w}, got {codes:?}", p.display());
        }
    }
}
