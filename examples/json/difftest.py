#!/usr/bin/env python3
"""Differential test of examples/json/json.ts against JSON.parse.

    python3 examples/json/difftest.py [fixed|full] [--rattle]

1. Generates the corpus (examples/json/corpus.mjs) with the expected answers
   of the oracle: a fatal TextDecoder followed by JSON.parse, under Node. In
   `fixed` mode the generated corpus must equal the committed
   examples/json/corpus.tsv, which `cargo test` uses (json_validator_corpus).
2. `zoni diff` runs every case through the TypeScript under Node, the Core
   interpreter, lowered Core, the C build and the Rattle backend's Rust via
   rustc (and Rattle itself with --rattle): all must agree.
3. The C build, the TypeScript under Bun and the hand-written Rust validator
   in bench/json must each give the oracle's answer on every case.
"""
import os, shutil, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HERE = os.path.join(ROOT, "examples", "json")
OUT = os.path.join(ROOT, "out", "json")
TARGET = os.environ.get("CARGO_TARGET_DIR", os.path.join(ROOT, "target"))
ZONI = os.path.join(TARGET, "release", "zoni")


def run(cmd, **kw):
    return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw).stdout


def compare(label, got, cases):
    wrong = [(c, g) for c, g in zip(cases, got) if g != c[2]]
    if len(got) != len(cases):
        print(f"FAIL {label}: {len(got)} results for {len(cases)} cases")
        return False
    print(f"{'ok  ' if not wrong else 'FAIL'} {label}: {len(cases) - len(wrong)}/{len(cases)} match the oracle")
    for c, g in wrong[:10]:
        print(f"     {c[0]} {c[1][:120]}: expected {c[2]}, got {g}")
    return not wrong


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 and not sys.argv[1].startswith("--") else "fixed"
    rattle = "--rattle" in sys.argv
    os.makedirs(OUT, exist_ok=True)
    subprocess.run(["cargo", "build", "--release", "-q"], cwd=ROOT, check=True)
    print(f"node {run(['node', '--version']).strip()}, corpus mode {mode}")

    tsv = run(["node", os.path.join(HERE, "corpus.mjs"), mode])
    ok = True
    if mode == "fixed":
        with open(os.path.join(HERE, "corpus.tsv")) as f:
            committed = f.read()
        same = committed == tsv
        ok &= same
        print(f"{'ok  ' if same else 'FAIL'} examples/json/corpus.tsv is {'up to date' if same else 'stale: regenerate it'}")
    cases = [tuple(l.split("\t")) for l in tsv.splitlines()]
    inputs = "".join(f"{f}\t{h}\n" for f, h, _ in cases)
    valid = sum(1 for c in cases if c[0] == "validateJson" and c[2] == "true")
    print(f"{len(cases)} cases ({valid} valid texts)")

    with open(os.path.join(HERE, "json.ts")) as f:
        src = f.read()
    diff_ts = os.path.join(OUT, f"diff-{mode}.ts")
    with open(diff_ts, "w") as f:
        f.write(src + "".join(f"// @case {c} {h}\n" for c, h, _ in cases))
    flags = ["--cases", "0", "--native"]
    if shutil.which("rustc"):
        flags.append("--rust")
    if rattle:
        flags.append("--rattle")
    d = subprocess.run([ZONI, "diff", *flags, diff_ts], capture_output=True, text=True)
    summary = [l for l in (d.stdout + d.stderr).splitlines() if "cases," in l or "mismatch" in l.lower()]
    last = summary[-1] if summary else (d.stdout + d.stderr).strip()[-500:]
    print(f"{'ok  ' if d.returncode == 0 else 'FAIL'} zoni diff: {last}")
    ok &= d.returncode == 0

    exe = os.path.join(OUT, "json")
    run([ZONI, "build", os.path.join(HERE, "json.ts"), "-o", exe])
    ok &= compare("C build (trap proofs)", run([exe], input=inputs).splitlines(), cases)
    if shutil.which("bun"):
        got = run(["bun", os.path.join(ROOT, "tools", "node-runner.mjs"), os.path.join(HERE, "json.ts")], input=inputs).splitlines()
        ok &= compare("TypeScript under Bun", got, cases)
    if shutil.which("rustc"):
        rust = os.path.join(OUT, "reference")
        run(["rustc", "-C", "opt-level=3", "-o", rust, os.path.join(ROOT, "bench", "json", "reference.rs")])
        vcases = [c for c in cases if c[0] == "validateJson"]
        got = run([rust, "--check"], input="".join(f"{f}\t{h}\n" for f, h, _ in vcases)).splitlines()
        ok &= compare("bench/json/reference.rs", got, vcases)
    print("PASS" if ok else "FAIL")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
