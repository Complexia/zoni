# Benchmarks

Each benchmark compares Zoni-compiled native code with hand-written Rust (and C++ where there is one), Node and Bun, on one machine, with a reproducible script. Results with checks that Z3 proved unreachable are reported separately from builds that keep every check, and from builds Rattle proves memory safe.

| Benchmark | Workload | Source | Script | Headline (see its README for the table, load and caveats) |
| --- | --- | --- | --- | --- |
| [http](http/README.md) | Find `Content-Length` in a 334-byte request head | TypeScript and `.zn` | `python3 bench/http/run.py 2000000 5` | `.zn` → native 0.75× Rust's time; TypeScript → native 1.23× |
| [params](params/README.md) | The JSON validator written with position helpers, 25 KB × N | TypeScript (`bench/params/helpers.ts`) | `python3 bench/params/run.py BEFORE/zoni AFTER/zoni --n 10000 --runs 9` | Interprocedural specialization (E31): 2139 → 695 ms median against the previous main (machine loaded). Checks proved unreachable (E36): 747 → 645 ms, 335 → 388 MB/s (load average 3–4) |
| [sniff](sniff/README.md) | Binary-content heuristic over 8,000 bytes | TypeScript | `python3 bench/sniff/run.py 200000 9` | 0.80× Rust's time with checks proved away, 1.69× with every check kept (machine loaded) |
| [json](json/README.md) | Strict RFC 8259 validation of 1–4 MB documents | TypeScript (`examples/json`) | `python3 bench/json/run.py 40 11` | Checks proved away: 0.5–1.2× the throughput of a hand-written Rust validator across two runs (machine loaded) |
| [addon-app](../examples/addon-app/README.md) | The JSON validator as a Node-API addon, called from TypeScript, against the same TypeScript under the JIT | TypeScript (`examples/json`) | `node examples/addon-app/bench.ts` (and `bun`), after `zoni build` there | 0.5–0.8× the TypeScript on 160-byte documents (boundary cost); on larger ones 1.5–2.1× under Node and 1.0–1.5× under Bun (machine loaded, journal E33) |
