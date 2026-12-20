# HTTP header benchmark

One algorithm, six implementations: find `Content-Length` in a 334-byte request head and parse its value, without allocating. Each program runs the parse N times. The view alternates between the full head and one byte shorter, so a compiler cannot hoist the call out of the loop. Each prints a checksum, and all checksums must agree.

| File | Implementation |
| --- | --- |
| `bench.ts` | TypeScript with `"use native"`: run by Node, and compiled by Zoni |
| `headers.zn` | The same algorithm in `.zn`. `zoni prove` proves all of it (no traps, no allocation) |
| `reference.rs` | Rust: slices, `usize` and `Option` |
| `reference.cpp` | C++20: `std::span` and `std::optional` |

```sh
python3 bench/http/run.py 2000000 5   # ZONI_RATTLE=/path/to/rattle adds the Rattle rows
```

## Results (2026-12-20)

Intel Core i7-10750H, Linux, rustc 1.100.1, Clang 22.1.8, GCC 16.2.1, Node 26.8.2, Rattle at `3237c1496` (stage 2 compiler, `-O3`, no proofs). Wall time includes process start (about 1 ms for the native programs, about 40 ms for Node). Best of 3, while Rattle's bootstrap was still running on other cores.

| Implementation | Time | ns/parse | vs Rust |
| --- | --- | --- | --- |
| Zoni (TypeScript → native) | 424 ms | 212 | 1.18× |
| Zoni (.zn → native) | 270 ms | 135 | 0.75× |
| Zoni (TypeScript → Rattle) | 683 ms | 341 | 1.89× |
| Zoni (.zn → Rattle) | 270 ms | 135 | 0.75× |
| Zoni (TypeScript → Rattle dialect, via rustc) | 436 ms | 218 | 1.21× |
| Zoni (.zn → Rattle dialect, via rustc) | 340 ms | 170 | 0.94× |
| Rust (rustc -O3) | 360 ms | 180 | 1.00× |
| C++ (clang++ -O2) | 355 ms | 177 | 0.98× |
| C++ (g++ -O2) | 332 ms | 166 | 0.92× |
| JavaScript (Node, same TypeScript) | 1276 ms | 638 | 3.54× |

Before interprocedural specialization (see `docs/JOURNAL.md`, E7), TypeScript compiled natively took 2466 ms (6.35× Rust), about 2× slower than Node. Every index then went through a JavaScript number check on a `double`.

## How to read this

- This is one microbenchmark on one machine. It shows that the generated code is in the same class as hand-written Rust and C++. It does not rank them. The spread among Rust, C++ and `.zn` (0.75×–1.04×) comes from code-shape details. For example, Rust and C++ compare the header name with `memcmp`, while the `.zn` code uses a byte loop that suits short names.
- The TypeScript version keeps JavaScript semantics at its exported entry points (`number` arguments can be fractional, NaN or −0). Integer code applies only inside, where every call site is proved to pass exact integers.
- The "native" Zoni executables use the unverified C backend through Clang. Bounds and overflow checks the proofs did not remove are still in the code.
- The "Rattle dialect" rows are the Rattle backend's source compiled by `rustc` instead of Rattle. That code never panics: every trap is an explicit `Result` error propagated with `?`, and the call depth is passed as a parameter. The cost is small, 0.94×–1.20× Rust.
- The "Rattle" rows are compiled by Rattle itself: its `bodies`, `object -O3` and `link --unproved` steps, against a standard library compiled at O3 (`zoni build --backend rattle`). No proofs ran. The `.zn` parser matches the C backend. The TypeScript version is slower than through `rustc`; its code calls more small helpers (JavaScript number conversions), and Rattle's optimizer inlines less than LLVM. Rattle's baseline code generator, without `-O3`, is about 250× slower.
