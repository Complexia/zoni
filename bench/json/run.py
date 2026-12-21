#!/usr/bin/env python3
"""Build and time the JSON validator benchmark across implementations.

Each program validates one input N times, every other time without its last
byte (so half the calls fail, at the very end), and prints how many calls
said "valid". Every implementation must print the same count.

Throughput is N x size / (median time with N iterations - median time with
0 iterations): the 0-iteration runs measure process start, reading the input
(the Zoni executables get it as hex on stdin) and, for JSON.parse "string",
decoding it, and are subtracted. Runs of the
two kinds alternate. The load average is sampled before every run and
reported, since the machine may be shared.

Usage: python3 bench/json/run.py [iterations] [runs] [--file PATH ...]
  Inputs are generated deterministically (bench/json/inputs.py); --file adds
  any other JSON file. ZONI_RATTLE adds the Rattle rows; with ZONI_BAZEL, the
  proved one too.
"""
import os, platform, shutil, statistics, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HERE = os.path.join(ROOT, "bench", "json")
OUT = os.path.join(ROOT, "out", "bench-json")
TARGET = os.environ.get("CARGO_TARGET_DIR", os.path.join(ROOT, "target"))
ZONI = os.path.join(TARGET, "release", "zoni")

sys.path.insert(0, HERE)
import inputs  # noqa: E402

args = [a for a in sys.argv[1:]]
extra = []
while "--file" in args:
    k = args.index("--file")
    extra.append(args[k + 1])
    del args[k : k + 2]
N = int(args[0]) if len(args) > 0 else 40
RUNS = int(args[1]) if len(args) > 1 else 5
loads = []


def sh(cmd, **kw):
    return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw)


def version(cmd):
    try:
        return sh(cmd).stdout.strip().splitlines()[0]
    except Exception:
        return "missing"


def build():
    os.makedirs(OUT, exist_ok=True)
    subprocess.run(["cargo", "build", "--release", "-q"], cwd=ROOT, check=True)
    with open(os.path.join(ROOT, "examples", "json", "json.ts")) as f, open(os.path.join(HERE, "bench-tail.ts")) as g:
        bench_ts = os.path.join(OUT, "bench.ts")
        with open(bench_ts, "w") as o:
            o.write(f.read() + g.read())
    progs = {}

    def zoni(label, out, *flags):
        r = sh([ZONI, "build", *flags, bench_ts, "-o", os.path.join(OUT, out)])
        proved = [l.split("`")[1] for l in r.stderr.splitlines() + r.stdout.splitlines() if "Z3 proved the lowered code free of traps" in l]
        print(f"built {label}; trap proofs: {', '.join(proved) or 'none'}", file=sys.stderr)
        # Through the batch protocol on stdin, since the Rattle backend's
        # executables do not read `@file` arguments (journal E30).
        progs[label] = lambda f, n, exe=os.path.join(OUT, out): ([exe], batch_line(f, n))

    zoni("Zoni (TypeScript → C), checks proved away", "zoni-proved")
    zoni("Zoni (TypeScript → C), every check kept", "zoni-checked", "--no-trap-proofs")
    if shutil.which("rustc"):
        zoni("Zoni (TypeScript → Rattle dialect, via rustc)", "zoni-rust", "--backend", "rust")
    if os.environ.get("ZONI_RATTLE"):
        zoni("Zoni (TypeScript → Rattle, -O3, unproved)", "zoni-rattle", "--backend", "rattle")
        if shutil.which(os.environ.get("ZONI_BAZEL", "bazel")):
            zoni("Zoni (TypeScript → Rattle, proved)", "zoni-rattle-proved", "--backend", "rattle", "--proved")
    if shutil.which("rustc"):
        exe = os.path.join(OUT, "rust")
        sh(["rustc", "-C", "opt-level=3", "-C", "panic=abort", "-o", exe, os.path.join(HERE, "reference.rs")])
        progs["Rust, hand-written validator (rustc -O3)"] = lambda f, n, exe=exe: [exe, f, str(n)]
    if shutil.which("cargo"):
        try:
            sh(["cargo", "build", "--release", "--offline", "--target-dir", os.path.join(OUT, "serde-target")], cwd=os.path.join(HERE, "serde"))
            exe = os.path.join(OUT, "serde-target", "release", "bench-json-serde")
            progs["Rust, serde_json IgnoredAny from_slice (no UTF-8 check)"] = lambda f, n, exe=exe: [exe, "slice", f, str(n)]
            progs["Rust, str::from_utf8 + serde_json IgnoredAny"] = lambda f, n, exe=exe: [exe, "str", f, str(n)]
        except subprocess.CalledProcessError as e:
            print(f"serde_json rows skipped (offline build failed): {e.stderr[-300:]}", file=sys.stderr)
    for js in ["node", "bun"]:
        if shutil.which(js):
            base = [js, "--no-warnings"] if js == "node" else [js]
            name = js.capitalize()
            progs[f"{name}, same TypeScript validator (JIT)"] = lambda f, n, b=base: b + [os.path.join(HERE, "run-js.mjs"), bench_ts, f, str(n)]
            progs[f"{name}, TextDecoder (fatal) + JSON.parse"] = lambda f, n, b=base: b + [os.path.join(HERE, "run-parse.mjs"), "bytes", f, str(n)]
            progs[f"{name}, JSON.parse of a decoded string"] = lambda f, n, b=base: b + [os.path.join(HERE, "run-parse.mjs"), "string", f, str(n)]
    return progs


_lines = {}


def batch_line(path, n):
    """`bench<TAB>hex:..<TAB>n` for a Zoni executable's batch protocol."""
    if path not in _lines:
        with open(path, "rb") as f:
            _lines[path] = "bench\thex:" + f.read().hex()
    return f"{_lines[path]}\t{n}\n"


def timed(cmd):
    argv, stdin = cmd if isinstance(cmd, tuple) else (cmd, None)
    loads.append(os.getloadavg()[0])
    t = time.perf_counter()
    out = subprocess.run(argv, check=True, capture_output=True, text=True, input=stdin).stdout.strip()
    return time.perf_counter() - t, out


def main():
    progs = build()
    files = dict(inputs.write_all(os.path.join(OUT, "inputs")))
    for p in extra:
        files[os.path.basename(p)] = p
    sizes = {k: os.path.getsize(p) for k, p in files.items()}
    print(f"{platform.processor() or platform.machine()}, {os.cpu_count()} threads; {version(['rustc', '--version'])}; {version(['clang', '--version'])}; node {version(['node', '--version'])}; bun {version(['bun', '--version'])}")
    print(f"{N} validations per run, {RUNS} runs with N and {RUNS} with 0 iterations, alternating\n")
    table = {}
    counts = {}
    for name, cmd in progs.items():
        for inp, path in files.items():
            tn, t0 = [], []
            for _ in range(RUNS):
                dt, out = timed(cmd(path, N))
                tn.append(dt)
                counts.setdefault(inp, set()).add(out)
                t0.append(timed(cmd(path, 0))[0])
            work = statistics.median(tn) - statistics.median(t0)
            table[(name, inp)] = (N * sizes[inp] / work / 1e6 if work > 0 else float("nan"), statistics.median(tn), statistics.median(t0), min(tn), max(tn), out)
            print(f"{name} / {inp}: {table[(name, inp)][0]:.0f} MB/s (median {statistics.median(tn)*1000:.0f} ms, start {statistics.median(t0)*1000:.0f} ms), result {out}", file=sys.stderr)
    print("Throughput in MB/s (10^6 bytes per second; higher is better):\n")
    print("| Implementation | " + " | ".join(f"{k} ({sizes[k] / 1e6:.1f} MB)" for k in files) + " |")
    print("| --- |" + " --- |" * len(files))
    for name in progs:
        print(f"| {name} | " + " | ".join(f"{table[(name, k)][0]:.0f}" for k in files) + " |")
    print("\nMedian wall time per run with N iterations (min-max), and with 0:\n")
    print("| Implementation | " + " | ".join(files) + " |")
    print("| --- |" + " --- |" * len(files))
    for name in progs:
        print(f"| {name} | " + " | ".join(f"{table[(name, k)][1]*1000:.0f} ms ({table[(name, k)][3]*1000:.0f}-{table[(name, k)][4]*1000:.0f}), 0: {table[(name, k)][2]*1000:.0f} ms" for k in files) + " |")
    print(f"\nLoad average (1 min) over the runs: min {min(loads):.1f}, median {statistics.median(loads):.1f}, max {max(loads):.1f}")
    bad = {k: v for k, v in counts.items() if len(v) != 1}
    print("Results agree: " + ", ".join(f"{k} {next(iter(v))}" for k, v in counts.items() if len(v) == 1))
    if bad:
        print(f"RESULTS DISAGREE: {bad}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
