# Status

Last updated 2026-12-20.

| Component | State |
| --- | --- |
| Core IR, checker, printer | v0 working: integers, f64, bools, structs, options, slices, in-out parameters, field assignment, loop invariants, contracts |
| Reference interpreter | v0 working: traps, allocation counting, JS-style display, contract checking (`--contracts`) |
| TypeScript frontend | v0 subset (see [TYPESCRIPT_SUBSET.md](TYPESCRIPT_SUBSET.md)) |
| `.zn` frontend | v0 working (see [ZN.md](ZN.md)): structs, enums, `Result<(), E>`, borrows, moves, contracts, `mutate(..)` effects |
| Number lowering | Working: intervals, guards, loops with threshold widening, retyping of locals and returns |
| Differential testing | `zoni diff` across Node, Core, lowered Core and native |
| C backend → native executable | Working, unverified |
| Effects, allocation budgets | Working: `zoni verify`, call-path diagnostics, evidence report |
| SMT proofs | Working: `zoni prove` (Z3), with loop invariants (`.zn`), modular calls, small counterexamples and replay in the interpreter. `f64` is exact IEEE-754 with JavaScript conversions. Exact-integer values stay in linear arithmetic. FP division can time out. TypeScript loops take `"invariant …"` directives |
| Reproducible demo | `./demo.sh` checks each headline claim (PASS/FAIL per step) |
| Evidence freshness | Working: `zoni verify --save`, `zoni evidence` |
| Rattle backend | Working, unproved. `zoni build --backend rattle` compiles with Rattle itself (`ZONI_RATTLE` names a bootstrapped checkout), and `zoni diff --rattle` adds it as an engine. Every conformance and example program agrees with Node, the interpreter, C and `rustc`. Rattle's baseline code generator is about 200× slower than the C backend. Optimized (`-O3`) and proved builds are next |

Run the whole suite with `cargo test`. It uses Node, Clang and Z3 (`ZONI_Z3`) when they are installed and skips what is missing.
