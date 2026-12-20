# HTTP header benchmark

One algorithm, six implementations: find `Content-Length` in a 334-byte request head and parse its value, without allocating. Each program runs the parse N times. The view alternates between the full head and one byte shorter, so a compiler cannot hoist the call out of the loop. Each prints a checksum, and all checksums must agree.

| File | Implementation |
| --- | --- |
| `bench.ts` | TypeScript with `"use native"`: run by Node, and compiled by Zoni |
| `headers.zn` | The same algorithm in `.zn`. `zoni prove` proves all of it (no traps, no allocation) |
| `reference.rs` | Rust: slices, `usize` and `Option` |
| `reference.cpp` | C++20: `std::span` and `std::optional` |

```sh
python3 bench/http/run.py 2000000 5   # ZONI_RATTLE=/path/to/rattle adds the Rattle rows; ZONI_BAZEL too, the proved ones
```

## Results (2026-12-20)

Intel Core i7-10750H, Linux, rustc 1.100.1, Clang 22.1.8, GCC 16.2.1, Node 26.8.2, Rattle at `3237c1496` (bootstrapped, `-O3`). Wall time includes process start (about 1 ms for the native programs, about 40 ms for Node). Best of 5.

| Implementation | Time | ns/parse | vs Rust |
| --- | --- | --- | --- |
| Zoni (TypeScript → native) | 454 ms | 227 | 1.23× |
| Zoni (.zn → native) | 276 ms | 138 | 0.75× |
| Zoni (TypeScript → Rattle) | 677 ms | 339 | 1.84× |
| Zoni (.zn → Rattle) | 274 ms | 137 | 0.74× |
| Zoni (TypeScript → Rattle, **proved**) | 672 ms | 336 | 1.82× |
| Zoni (.zn → Rattle, **proved**) | 284 ms | 142 | 0.77× |
| Zoni (TypeScript → Rattle dialect, via rustc) | 451 ms | 225 | 1.22× |
| Zoni (.zn → Rattle dialect, via rustc) | 349 ms | 175 | 0.95× |
| Rust (rustc -O3) | 369 ms | 184 | 1.00× |
| C++ (clang++ -O2) | 373 ms | 187 | 1.01× |
| C++ (g++ -O2) | 355 ms | 178 | 0.96× |
| JavaScript (Node, same TypeScript) | 1317 ms | 659 | 3.57× |

Before interprocedural specialization (see `docs/JOURNAL.md`, E7), TypeScript compiled natively took 2466 ms (6.35× Rust), about 2× slower than Node. Every index then went through a JavaScript number check on a `double`.

## How to read this

- This is one microbenchmark on one machine. It shows that the generated code is in the same class as hand-written Rust and C++. It does not rank them. The spread among Rust, C++ and `.zn` (0.75×–1.04×) comes from code-shape details. For example, Rust and C++ compare the header name with `memcmp`, while the `.zn` code uses a byte loop that suits short names.
- The TypeScript version keeps JavaScript semantics at its exported entry points (`number` arguments can be fractional, NaN or −0). Integer code applies only inside, where every call site is proved to pass exact integers.
- The "native" Zoni executables use the unverified C backend through Clang. Bounds and overflow checks the proofs did not remove are still in the code.
- The "Rattle dialect" rows are the Rattle backend's source compiled by `rustc` instead of Rattle. That code never panics: every trap is an explicit `Result` error propagated with `?`, and the call depth is passed as a parameter. The cost is small, 0.95×–1.22× Rust.
- The "Rattle" rows are compiled by Rattle itself: its `bodies`, `object -O3` and `link --unproved` steps, against a standard library compiled at O3 (`zoni build --backend rattle`). No proofs ran. The `.zn` parser matches the C backend. The TypeScript version is slower than through `rustc`; its code calls more small helpers (JavaScript number conversions), and Rattle's optimizer inlines less than LLVM. Rattle's baseline code generator, without `-O3`, is about 250× slower.
- The "proved" rows are built with `--proved`. Before linking, Rattle proves the program and its standard library free of undefined behavior, and proves every generated function `#[never_panics]` (Rattle's Bazel rules, `o3 = True`). A proved binary is compiled whole by its verdict, a different pipeline from the unproved `-O3` build. The proved `.zn` parser has ranged from 0.77× to 0.94× Rust across small source changes (journal E18). The whole-program compile inlines differently from the `-O3` build, and its speed is sensitive to that. With loop invariants (E17) it is 0.77×, close to the unproved 0.74×.
