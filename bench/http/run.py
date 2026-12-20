#!/usr/bin/env python3
"""Build and time the HTTP header benchmark across implementations.

Each program parses Content-Length from the same request head N times (the
view alternates between the full head and one byte shorter) and prints a
checksum. All checksums must agree. Reports the best of several runs.

Usage: python3 bench/http/run.py [iterations] [runs]
"""
import os, shutil, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HERE = os.path.join(ROOT, "bench", "http")
OUT = os.path.join(ROOT, "out", "bench-http")
ZONI = os.path.join(ROOT, "target", "release", "zoni")
N = int(sys.argv[1]) if len(sys.argv) > 1 else 2_000_000
RUNS = int(sys.argv[2]) if len(sys.argv) > 2 else 5

HEAD = (
    b"POST /api/v1/orders HTTP/1.1\r\n"
    b"Host: shop.example.com\r\n"
    b"User-Agent: bench/1.0\r\n"
    b"Accept: application/json\r\n"
    b"Accept-Encoding: gzip, deflate, br\r\n"
    b"Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789\r\n"
    b"Content-Type: application/json\r\n"
    b"X-Request-Id: 7f3c2a10-1b2c-4d5e-8f90-a1b2c3d4e5f6\r\n"
    b"Content-Length: 1048576\r\n"
    b"Connection: keep-alive\r\n"
    b"\r\n"
)
ARGS = ["hex:" + HEAD.hex(), "hex:" + b"Content-Length".hex(), str(N)]


def sh(cmd, **kw):
    subprocess.run(cmd, check=True, **kw)


def build():
    os.makedirs(OUT, exist_ok=True)
    sh(["cargo", "build", "--release", "-q"], cwd=ROOT)
    progs = {}
    sh([ZONI, "build", os.path.join(HERE, "bench.ts"), "-o", os.path.join(OUT, "zoni-ts")])
    progs["Zoni (TypeScript → native)"] = [os.path.join(OUT, "zoni-ts"), "bench"]
    sh([ZONI, "build", os.path.join(HERE, "headers.zn"), "-o", os.path.join(OUT, "zoni-zn")])
    progs["Zoni (.zn → native)"] = [os.path.join(OUT, "zoni-zn"), "bench"]
    if shutil.which("rustc"):
        # The Rattle backend's output, compiled as Rust (no Rattle toolchain needed).
        sh([ZONI, "build", "--backend", "rust", os.path.join(HERE, "bench.ts"), "-o", os.path.join(OUT, "zoni-ts-rt")])
        progs["Zoni (TypeScript → Rattle dialect, via rustc)"] = [os.path.join(OUT, "zoni-ts-rt"), "bench"]
        sh([ZONI, "build", "--backend", "rust", os.path.join(HERE, "headers.zn"), "-o", os.path.join(OUT, "zoni-zn-rt")])
        progs["Zoni (.zn → Rattle dialect, via rustc)"] = [os.path.join(OUT, "zoni-zn-rt"), "bench"]
    if os.environ.get("ZONI_RATTLE"):
        # Compiled by Rattle itself (no proofs, baseline code generator).
        sh([ZONI, "build", "--backend", "rattle", os.path.join(HERE, "bench.ts"), "-o", os.path.join(OUT, "zoni-ts-rattle")])
        progs["Zoni (TypeScript → Rattle)"] = [os.path.join(OUT, "zoni-ts-rattle"), "bench"]
        sh([ZONI, "build", "--backend", "rattle", os.path.join(HERE, "headers.zn"), "-o", os.path.join(OUT, "zoni-zn-rattle")])
        progs["Zoni (.zn → Rattle)"] = [os.path.join(OUT, "zoni-zn-rattle"), "bench"]
    if os.environ.get("ZONI_RATTLE") and shutil.which(os.environ.get("ZONI_BAZEL", "bazel")):
        # Proved by Rattle (memory safety, no undefined behavior), then O3.
        sh([ZONI, "build", "--backend", "rattle", "--proved", os.path.join(HERE, "bench.ts"), "-o", os.path.join(OUT, "zoni-ts-proved")])
        progs["Zoni (TypeScript → Rattle, proved)"] = [os.path.join(OUT, "zoni-ts-proved"), "bench"]
        sh([ZONI, "build", "--backend", "rattle", "--proved", os.path.join(HERE, "headers.zn"), "-o", os.path.join(OUT, "zoni-zn-proved")])
        progs["Zoni (.zn → Rattle, proved)"] = [os.path.join(OUT, "zoni-zn-proved"), "bench"]
    if shutil.which("rustc"):
        sh(["rustc", "-C", "opt-level=3", "-C", "panic=abort", "-o", os.path.join(OUT, "rust"), os.path.join(HERE, "reference.rs")])
        progs["Rust (rustc -O3)"] = [os.path.join(OUT, "rust")]
    for cxx in ["clang++", "g++"]:
        if shutil.which(cxx):
            sh([cxx, "-O2", "-std=c++20", "-o", os.path.join(OUT, cxx), os.path.join(HERE, "reference.cpp")])
            progs[f"C++ ({cxx} -O2)"] = [os.path.join(OUT, cxx)]
    if shutil.which("node"):
        progs["JavaScript (Node, same TypeScript)"] = ["node", "--no-warnings", os.path.join(HERE, "run-node.mjs")]
    return progs


def main():
    progs = build()
    rows, sums = [], set()
    for name, cmd in progs.items():
        best = None
        for _ in range(RUNS):
            t = time.perf_counter()
            out = subprocess.run(cmd + ARGS, check=True, capture_output=True, text=True).stdout.strip()
            dt = time.perf_counter() - t
            best = dt if best is None else min(best, dt)
        sums.add(out)
        rows.append((name, best, out))
    base = min(r[1] for r in rows if "Rust" in r[0]) if any("Rust" in r[0] for r in rows) else rows[0][1]
    print(f"{N:,} parses of a {len(HEAD)}-byte request head, best of {RUNS} (wall time, includes process start)\n")
    print("| Implementation | Time | ns/parse | vs Rust | Checksum |")
    print("| --- | --- | --- | --- | --- |")
    for name, dt, out in rows:
        print(f"| {name} | {dt*1000:.1f} ms | {dt*1e9/N:.1f} | {dt/base:.2f}× | {out} |")
    if len(sums) != 1:
        print("\nCHECKSUMS DISAGREE", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
