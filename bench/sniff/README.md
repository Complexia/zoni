# Content-sniffing benchmark

A heuristic in the shape of real application code, typical TypeScript where every quantity is a `number`. It scans the first `min(length, 8000)` bytes, returns early on a NUL byte, counts control bytes, and finally tests `control / n > 0.3`. It is the public, independently written equivalent of the first real workload (journal E23).

| File | Implementation |
| --- | --- |
| `bench.ts` | TypeScript with `"use native"`, run by Node and Bun and compiled by Zoni |
| `reference.rs` | Rust, as a Rust programmer would port it: `usize` counters and a floating-point ratio |
| `reference.cpp` | C++20: `std::span`, `size_t` counters and a `double` ratio |

Each program classifies a 10,000-byte buffer 200,000 times, from a view starting at offset `i % 1024`. Because the buffer's share of control bytes drifts, the answer depends on the offset (128,435 of the 200,000 calls say "binary"). Every implementation must print the same count.

```sh
python3 bench/sniff/run.py 200000 9   # ZONI_RATTLE adds the Rattle rows; with ZONI_BAZEL, the proved one
```

## What Zoni does with it

Number lowering proves `k < n <= data.length` and `control <= k <= n <= 8000`:
- `n`, `control` and `k` become `i64`;
- the read needs no JavaScript bounds check;
- `control / n > 0.3` becomes `10 * control > 3 * n` (`compiler/codegen/src/ratio.rs`), which is exact for every reachable `(control, n)`.

The loop facts become invariants, and Z3 proves the lowered function trap-free (`zoni prove --lowered`: 33 of 33 obligations). So the C build also omits the native bounds and overflow checks. The "every check kept" row is the same build with `--no-trap-proofs`.

## Results (2026-12-21)

Intel Core i7-10750H, Linux, rustc 1.100.1, Clang 22.1.8, GCC 16.2.1, Node 26.8.2, Bun 1.3.3. Times are wall time over 9 runs and include process start (about 1 ms native, 20–40 ms for Node and Bun).

**The machine was heavily loaded** (load average 8–17, from parallel builds), so treat the ratios as indicative and look at the min column too. A run on an idle machine is still to be done.

| Implementation | min | median | max | vs Rust (median) |
| --- | --- | --- | --- | --- |
| Zoni (TypeScript → C, trap proofs) | 2002 ms | 2158 ms | 3438 ms | 0.80× |
| Zoni (TypeScript → C, every check kept) | 4148 ms | 4580 ms | 5649 ms | 1.69× |
| Zoni (TypeScript → Rattle dialect, via rustc) | 2112 ms | 2445 ms | 3414 ms | 0.90× |
| Zoni (TypeScript → Rattle, `-O3`) | 4528 ms | 4707 ms | 5535 ms | 1.74× |
| Zoni (TypeScript → Rattle, **proved**) | 4577 ms | 4874 ms | 6207 ms | 1.80× |
| Rust (rustc -O3) | 2467 ms | 2710 ms | 3246 ms | 1.00× |
| C++ (clang++ -O2) | 2090 ms | 2302 ms | 2672 ms | 0.85× |
| C++ (g++ -O2) | 2288 ms | 2535 ms | 4259 ms | 0.94× |
| JavaScript (Node) | 4174 ms | 4551 ms | 5396 ms | 1.68× |
| JavaScript (Bun) | 5299 ms | 5680 ms | 7390 ms | 2.10× |

## How to read this

- **The checks are the difference.** With both checks gone, Clang generates a tight loop for the branchy classification, and that build runs as fast as the C++ build. Keeping just the redundant bounds check and the overflow check on `control + 1` makes it about 2× slower.
- **Not the same guarantee.** The trap-proof build omits those checks because Z3 proved them unreachable in the code being compiled. That relies on Z3 and on Zoni's SMT encoding (TRUST.md). The Rattle "proved" row has a stronger, independent guarantee: Rattle proves the executable free of undefined behavior. But Rattle's optimizer keeps more of the loop's work, so it is the slowest native row here.
- **Rust and C++ divide.** They keep the floating-point division that the TypeScript states. Zoni's integer comparison is exact for this domain, and the ranges prove it. Branch misprediction on random control bytes dominates every row, so the division costs little.
- **This is one benchmark on one machine.** It shows the class of the generated code, not a ranking.
