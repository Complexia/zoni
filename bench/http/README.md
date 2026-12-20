# HTTP header benchmark

One algorithm, six implementations: find `Content-Length` in a 334-byte request head and parse its value, without allocating. Each program runs the parse N times. The view alternates between the full head and one byte shorter, so a compiler cannot hoist the call out of the loop. Each prints a checksum, and all checksums must agree.

| File | Implementation |
| --- | --- |
| `bench.ts` | TypeScript with `"use native"`: run by Node, and compiled by Zoni |
| `headers.zn` | The same algorithm in `.zn`. `zoni prove` proves all of it (no traps, no allocation) |
| `reference.rs` | Rust: slices, `usize` and `Option` |
| `reference.cpp` | C++20: `std::span` and `std::optional` |

```sh
python3 bench/http/run.py 2000000 5
```

## Results (2026-12-20)

Intel Core i7-10750H, Linux, rustc 1.100.1, Clang 22.1.8, GCC 16.2.1, Node 26.8.2. Wall time includes process start (about 1 ms for the native programs, about 40 ms for Node). Best of 5.

| Implementation | Time | ns/parse | vs Rust |
| --- | --- | --- | --- |
| Zoni (TypeScript → native) | 432 ms | 216 | 1.16× |
| Zoni (.zn → native) | 281 ms | 141 | 0.75× |
| Zoni (TypeScript → Rattle dialect, via rustc) | 438 ms | 219 | 1.20× |
| Zoni (.zn → Rattle dialect, via rustc) | 341 ms | 171 | 0.94× |
| Rust (rustc -O3) | 373 ms | 187 | 1.00× |
| C++ (clang++ -O2) | 387 ms | 194 | 1.04× |
| C++ (g++ -O2) | 348 ms | 174 | 0.93× |
| JavaScript (Node, same TypeScript) | 1303 ms | 652 | 3.49× |

Before interprocedural specialization (see `docs/JOURNAL.md`, E7), TypeScript compiled natively took 2466 ms (6.35× Rust), about 2× slower than Node. Every index then went through a JavaScript number check on a `double`.

## How to read this

- This is one microbenchmark on one machine. It shows that the generated code is in the same class as hand-written Rust and C++. It does not rank them. The spread among Rust, C++ and `.zn` (0.75×–1.04×) comes from code-shape details. For example, Rust and C++ compare the header name with `memcmp`, while the `.zn` code uses a byte loop that suits short names.
- The TypeScript version keeps JavaScript semantics at its exported entry points (`number` arguments can be fractional, NaN or −0). Integer code applies only inside, where every call site is proved to pass exact integers.
- The "native" Zoni executables use the unverified C backend through Clang. Bounds and overflow checks the proofs did not remove are still in the code.
- The "Rattle dialect" rows are the Rattle backend's source compiled by `rustc` instead of Rattle. That code never panics: every trap is an explicit `Result` error propagated with `?`, and the call depth is passed as a parameter. The cost is small, 0.94×–1.20× Rust.
