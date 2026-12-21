#!/usr/bin/env python3
"""Time `looksBinary` called from JavaScript: the TypeScript under the host's
JIT against the Zoni Node-API addon (`zoni build --target node`), in Node and
Bun. Times are in-process (no process start) over RUNS runs after a warm-up.

Usage: python3 bench/sniff/run_addon.py [iterations] [runs]
"""
import json, os, shutil, subprocess, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from run import ROOT, HERE, OUT, ZONI, N, RUNS, buffer, sh  # noqa: E402

os.makedirs(OUT, exist_ok=True)
sh(["cargo", "build", "--release", "-q"], cwd=ROOT)
lib = os.path.join(OUT, "bench.node")
sh([ZONI, "build", "--target", "node", os.path.join(HERE, "bench.ts"), "-o", lib])
data = os.path.join(OUT, "buffer.bin")
with open(data, "wb") as f:
    f.write(buffer())
counts = set()
print(f"{N} calls per run, {RUNS} runs\n")
print("| Host | Implementation | min | median | max |")
print("| --- | --- | --- | --- | --- |")
for host in ["node", "bun"]:
    if not shutil.which(host):
        print(f"skipping {host}: not installed")
        continue
    cmd = [host] + (["--no-warnings"] if host == "node" else []) + [os.path.join(HERE, "addon.mjs"), lib, data, str(N), str(RUNS)]
    rows = json.loads(subprocess.run(cmd, check=True, capture_output=True, text=True).stdout)
    for r in rows:
        counts.add(r["hits"])
        print(f"| {host} | {r['name']} | {r['min']:.0f} ms | {r['median']:.0f} ms | {r['max']:.0f} ms |")
assert len(counts) == 1, f"implementations disagree: {counts}"
print(f"\nevery implementation counted {counts.pop()} binary buffers")
