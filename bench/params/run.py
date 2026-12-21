#!/usr/bin/env python3
"""Time the helper-based JSON validator (`helpers.ts`) built by one or more
zoni binaries, to compare number lowering before and after a change
(journal E31).

Each build validates a deterministic 24 KiB JSON text N times, alternating
the full text (valid) and the text without its last byte (invalid only at
the end), so every call scans the whole input. Every build must print N/2.

Reports min, median and max wall time over RUNS runs, interleaving the
builds run by run so machine load affects each alike, plus the load
average before and after.

Usage: python3 bench/params/run.py ZONI_BIN [ZONI_BIN ...] [--n N] [--runs RUNS]
"""
import os, random, statistics, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))


def document():
    rng = random.Random(20261221)
    words = ["alpha", "beta", "gamma", "delta", "caf\u00e9", "na\u00efve", "\u65e5\u672c", "\U0001F600", "tab\\t", "q\\\"uote", "\\u00e9"]

    def value(depth):
        r = rng.random()
        if depth < 4 and r < 0.25:
            return "{" + ", ".join('"%s%d": %s' % (rng.choice(words), k, value(depth + 1)) for k in range(rng.randint(1, 6))) + "}"
        if depth < 4 and r < 0.45:
            return "[" + ",".join(value(depth + 1) for _ in range(rng.randint(1, 6))) + "]"
        if r < 0.65:
            return '"' + " ".join(rng.choice(words) for _ in range(rng.randint(1, 8))) + '"'
        if r < 0.85:
            return rng.choice(["0", "-1", "3.25", "1e10", "-0.5E-3", str(rng.randint(0, 10**9))])
        return rng.choice(["true", "false", "null"])

    items = []
    size = 0
    while size < 24 * 1024:
        v = value(0)
        items.append(v)
        size += len(v.encode()) + 2
    return ("{\"items\": [\n  " + ",\n  ".join(items) + "\n]}").encode()


def main():
    args = sys.argv[1:]
    n, runs = 20000, 9
    if "--n" in args:
        i = args.index("--n"); n = int(args[i + 1]); del args[i:i + 2]
    if "--runs" in args:
        i = args.index("--runs"); runs = int(args[i + 1]); del args[i:i + 2]
    if not args:
        sys.exit(__doc__)
    out = tempfile.mkdtemp(prefix="zoni-bench-params-")
    doc = os.path.join(out, "doc.json")
    with open(doc, "wb") as f:
        f.write(document())
    exes = []
    for k, z in enumerate(args):
        exe = os.path.join(out, f"build{k}")
        subprocess.run([z, "build", os.path.join(HERE, "helpers.ts"), "-o", exe], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        exes.append(exe)
    print(f"input: {os.path.getsize(doc)} bytes, {n} calls; load before: {os.getloadavg()}")
    times = [[] for _ in exes]
    for _ in range(runs):
        for k, exe in enumerate(exes):
            t = time.perf_counter()
            r = subprocess.run([exe, "bench", "@" + doc, str(n)], check=True, capture_output=True, text=True)
            times[k].append(time.perf_counter() - t)
            if r.stdout.strip() != str(n // 2):
                sys.exit(f"{args[k]}: printed {r.stdout.strip()!r}, expected {n // 2}")
    print(f"load after: {os.getloadavg()}")
    mb = os.path.getsize(doc) * n / 1e6
    for z, ts in zip(args, times):
        med = statistics.median(ts)
        print(f"{z}\n  min {min(ts)*1000:.0f} ms  median {med*1000:.0f} ms  max {max(ts)*1000:.0f} ms  ({mb / med:.0f} MB/s at the median)")


if __name__ == "__main__":
    main()
