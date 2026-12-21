#!/usr/bin/env python3
"""Build and time the content-sniffing benchmark across implementations.

Each program classifies a 10,000-byte buffer N times (8,000 bytes scanned per
call, from a view starting at offset i % 1024) and prints how many calls said
"binary". The buffer's share of control bytes drifts from about 37% down to
about 21%, so a scan's share crosses the 30% cutoff near the middle of the
offset range and the answer depends on the offset. All counts must agree.

Reports min, median and max wall time over RUNS runs (process start included:
about 1 ms for native programs, 20-40 ms for Node and Bun).

Usage: python3 bench/sniff/run.py [iterations] [runs]
  ZONI_RATTLE=... adds the Rattle rows; with ZONI_BAZEL, the proved row too.
"""
import os, random, shutil, statistics, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HERE = os.path.join(ROOT, "bench", "sniff")
OUT = os.path.join(ROOT, "out", "bench-sniff")
ZONI = os.path.join(os.environ.get("CARGO_TARGET_DIR", os.path.join(ROOT, "target")), "release", "zoni")
N = int(sys.argv[1]) if len(sys.argv) > 1 else 200_000
RUNS = int(sys.argv[2]) if len(sys.argv) > 2 else 7


def buffer():
    rng = random.Random(20261221)
    text = b"abcdefghijklmnopqrstuvwxyz ABCDEFGHIJ 0123456789 .,;:\t\n\r"
    control = bytes([1, 2, 3, 4, 5, 6, 7, 8, 14, 20, 27, 31, 127])
    out = bytearray()
    for i in range(10_000):
        share = 0.3667 - 0.16 * i / 10_000
        out.append(rng.choice(control) if rng.random() < share else rng.choice(text))
    return bytes(out)


ARGS = ["hex:" + buffer().hex(), str(N)]


def sh(cmd, **kw):
    subprocess.run(cmd, check=True, **kw)


def build():
    os.makedirs(OUT, exist_ok=True)
    sh(["cargo", "build", "--release", "-q"], cwd=ROOT)
    ts = os.path.join(HERE, "bench.ts")
    progs = {}

    def zoni(label, out, *flags):
        sh([ZONI, "build", *flags, ts, "-o", os.path.join(OUT, out)])
        progs[label] = [os.path.join(OUT, out), "bench"]

    zoni("Zoni (TypeScript → native)", "zoni-ts")
    zoni("Zoni (TypeScript → native, every check kept)", "zoni-ts-checked", "--no-trap-proofs")
    if shutil.which("rustc"):
        zoni("Zoni (TypeScript → Rattle dialect, via rustc)", "zoni-ts-rt", "--backend", "rust")
    if os.environ.get("ZONI_RATTLE"):
        zoni("Zoni (TypeScript → Rattle)", "zoni-ts-rattle", "--backend", "rattle")
        if shutil.which(os.environ.get("ZONI_BAZEL", "bazel")):
            zoni("Zoni (TypeScript → Rattle, proved)", "zoni-ts-proved", "--backend", "rattle", "--proved")
    if shutil.which("rustc"):
        sh(["rustc", "-C", "opt-level=3", "-C", "panic=abort", "-o", os.path.join(OUT, "rust"), os.path.join(HERE, "reference.rs")])
        progs["Rust (rustc -O3)"] = [os.path.join(OUT, "rust")]
    for cxx in ["clang++", "g++"]:
        if shutil.which(cxx):
            sh([cxx, "-O2", "-std=c++20", "-o", os.path.join(OUT, cxx), os.path.join(HERE, "reference.cpp")])
            progs[f"C++ ({cxx} -O2)"] = [os.path.join(OUT, cxx)]
    if shutil.which("node"):
        progs["JavaScript (Node, same TypeScript)"] = ["node", "--no-warnings", os.path.join(HERE, "run-js.mjs")]
    if shutil.which("bun"):
        progs["JavaScript (Bun, same TypeScript)"] = ["bun", os.path.join(HERE, "run-js.mjs")]
    return progs


def main():
    progs = build()
    rows, outs = [], set()
    for name, cmd in progs.items():
        times = []
        for _ in range(RUNS):
            t = time.perf_counter()
            out = subprocess.run(cmd + ARGS, check=True, capture_output=True, text=True).stdout.strip()
            times.append(time.perf_counter() - t)
            outs.add(out)
        rows.append((name, sorted(times), out))
    base = statistics.median(next(t for n, t, _ in rows if n.startswith("Rust")))
    scanned = N * 8000
    print(f"{N:,} calls x 8,000 bytes, {RUNS} runs (wall time, includes process start)\n")
    print("| Implementation | min | median | max | ns/byte (median) | vs Rust (median) | Result |")
    print("| --- | --- | --- | --- | --- | --- | --- |")
    for name, t, out in rows:
        med = statistics.median(t)
        print(f"| {name} | {t[0]*1000:.0f} ms | {med*1000:.0f} ms | {t[-1]*1000:.0f} ms | {med*1e9/scanned:.3f} | {med/base:.2f}× | {out} |")
    if len(outs) != 1:
        print("\nRESULTS DISAGREE", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
