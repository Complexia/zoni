# JSON validation benchmark

Strict RFC 8259 validation of byte buffers (`examples/json/json.ts`, `validateJson`) against hand-written Rust, serde_json, and `JSON.parse` in Node and Bun, plus the same TypeScript validator run by each JIT.

```sh
python3 bench/json/run.py 40 11            # 40 validations per run, 11 runs of each kind
python3 bench/json/run.py 40 11 --file some.json
```

The inputs (`inputs.py`) are generated deterministically, at about 4 MB each:
- `records`: an array of objects;
- `deep`: nesting up to the validator's 256-level limit;
- `strings`: string-heavy, with escapes and multi-byte UTF-8;
- `numbers`: number-heavy.

`browser_protocol.json` (1.2 MB) is a public file from the `devtools-protocol` package in a local `node_modules`. It is not committed; pass any file with `--file`.

Each run validates one input N times. Every other call drops the last byte, so half the calls fail at the very end. Each implementation prints the count of valid results, and all must agree.

Throughput is N × size / (median time with N iterations − median time with 0 iterations). The 0-iteration runs measure process start and reading the input, and are subtracted. The Zoni executables read their input as hex on stdin. The two kinds of run alternate, and the load average is sampled before each run.

## Results

Measured on an i7-10750H (x86-64, 12 threads) with rustc 1.100.1, clang 22.1.8, Node 26.8.2 and Bun 1.3.3. The machine was shared with other jobs: load average 6.6–15.3 (median 10.7) over the runs. 11 runs of each kind.

| Implementation | records (4.0 MB) | deep (4.0 MB) | strings (4.0 MB) | numbers (4.0 MB) | browser_protocol.json (1.2 MB) |
| --- | --- | --- | --- | --- | --- |
| Zoni (TypeScript → C), checks proved away | 643 | 188 | 245 | 388 | 891 |
| Zoni (TypeScript → C), every check kept | 551 | 183 | 225 | 315 | 361 |
| Zoni (TypeScript → Rattle dialect, via rustc) | 565 | 180 | 248 | 411 | 833 |
| Zoni (TypeScript → Rattle, -O3, unproved) | 541 | 200 | 234 | 416 | 812 |
| Zoni (TypeScript → Rattle, proved) | 709 | 207 | 234 | 415 | 883 |
| Rust, hand-written validator (rustc -O3) | 862 | 299 | 229 | 421 | 724 |
| Rust, serde_json IgnoredAny from_slice (no UTF-8 check) | 610 | 207 | 2241 | 464 | 1210 |
| Rust, str::from_utf8 + serde_json IgnoredAny | 742 | 179 | 253 | 420 | 759 |
| Node, same TypeScript validator (JIT) | 336 | 158 | 240 | 270 | 413 |
| Node, TextDecoder (fatal) + JSON.parse | 166 | 25 | 248 | 62 | 159 |
| Node, JSON.parse of a decoded string | 117 | 20 | 313 | 87 | 257 |
| Bun, same TypeScript validator (JIT) | 405 | 127 | 224 | 259 | 399 |
| Bun, TextDecoder (fatal) + JSON.parse | 153 | 52 | 206 | 87 | 227 |
| Bun, JSON.parse of a decoded string | 148 | 48 | 318 | 73 | 388 |

An earlier run (7 runs of each kind, load 6.2–13.5, median 9.5) differed from this one by up to about 30% in single cells. Treat ratios as indicative until the benchmark is rerun on an idle machine.

## Reading the results

- **Zoni rows.** "Checks proved away" is the default C build: Z3 proved every function free of traps after number lowering, so its 119 run-time checks are compiled out (journal E30). "Every check kept" is `--no-trap-proofs`. "Rattle, proved" is the build whose machine code Rattle proves memory safe. These are kept separate, as everywhere in Zoni.
- **Against hand-written Rust.** With checks proved away, Zoni ran at 0.63–1.23× the Rust validator's throughput in this run, depending on the input, and 0.51–0.96× in the earlier run. Proving the checks away helped most on the real devtools file.
- **serde_json `IgnoredAny`** skips ignored strings without checking their UTF-8. On the corpus it accepted 13,898 inputs that are invalid JSON, so its "no UTF-8 check" row does less work than the others. With `str::from_utf8` first, it matches the oracle except on 70 inputs nested deeper than 256 (its depth limit is disabled here).
- **`JSON.parse`** builds the value, while the validators only accept or reject. Those rows show what a JS program pays to validate with the built-in, not a like-for-like parser comparison.
