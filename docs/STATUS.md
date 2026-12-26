# Status

Last updated 2026-12-26. Resumable project state and backlog: [STATE.md](STATE.md).

| Component | State |
| --- | --- |
| Core IR, checker, printer | v0 working: integers, f64, bools, structs, options, slices, in-out parameters, field assignment, loop invariants, contracts |
| Reference interpreter | v0 working: traps, allocation counting, JS-style display, contract checking (`--contracts`) |
| TypeScript frontend | v0 subset (see [TYPESCRIPT_SUBSET.md](TYPESCRIPT_SUBSET.md)), with inferred return types, module-level literal constants, `Uint8Array<…>` type arguments and optional or default `number` parameters. JavaScript early errors (duplicate parameters and declarations, reserved binding names) are rejected (`ZT0001`) where the file's module kind, ES module or CommonJS as Node decides it, makes them errors |
| `.zn` frontend | v0 working (see [ZN.md](ZN.md)): structs, enums, `Result<(), E>`, borrows, moves, contracts, `mutate(..)` effects |
| Number lowering | Working: intervals plus difference constraints, guarded integer entries for exported functions (E26), guards, loops with threshold widening, retyping of locals and returns, integer `Math.min`/`max`, exact integer forms of `n / d OP c` (`ratio.rs`). Inferred loop facts become invariants that Z3 checks (`zoni prove --lowered`). Interprocedural parameter facts are accepted only as post-fixpoints, and each specialized range becomes a `requires` that callers' proofs check (E31) |
| Differential testing | `zoni diff` across Node, Core, lowered Core and native |
| C backend → native executable | Working, unverified. Functions Z3 proves trap-free after lowering are compiled without the checks the proof covers (`--no-trap-proofs` keeps them) |
| Effects, allocation budgets | Working: `zoni verify`, call-path diagnostics, evidence report |
| SMT proofs | Working: `zoni prove` (Z3), with loop invariants (`.zn`), modular calls (an `ensures` is assumed only after the call returned), inlined calls with the code after them conditioned on the callee having returned (E34), small counterexamples and replay in the interpreter. `f64` is exact IEEE-754 with JavaScript conversions. Exact-integer values stay in linear arithmetic. FP division can time out. TypeScript loops take `"invariant …"` directives |
| Compatibility scoreboard | `zoni analyze <paths>` checks every function-like declaration as if it had `"use native"`, follows each through lowering, the Core checker and, optionally, the C build (`--build`) and Z3 (`--prove`), and ranks what blocks the rest (text or `--json`). On the pinned corpus (`corpus/`), 57 of 3138 functions are eligible (36 before journal E25). See [COMPATIBILITY.md](COMPATIBILITY.md) |
| Specification challenge | Working: `zoni challenge` plants Core-level mutants (constant returns, byte order, off-by-one, ignored parameters, missing mutations, arithmetic, always success or failure, allocations, loop termination) and reports the ones the contract still accepts, with an input that tells them apart. Results and the contracts it strengthened are in journal E24 |
| Node-API addons | Working: `zoni build --backend c --target node` builds one shared library that Node and Bun both load, plus a `.d.ts`. Arguments are checked, shared memory is copied, and worker arenas are freed (E28). `zoni diff --addon --addon-bun` runs every conformance program through it |
| Termination | Working: `decreases` measures on `.zn` loops and functions, with an implicit measure for `for` loops, proved by Z3 on Core and reported apart from partial correctness (E29). TypeScript has no syntax for them yet |
| Strict builds, build evidence | Working: `zoni build --strict` fails unless every stated guarantee is established; `--evidence FILE` writes per-function JSON (partial correctness, termination, trap freedom, memory safety, compiled-code contract, hashes, trusted base). E27 |
| Reproducible demo | `./demo.sh` checks each headline claim (PASS/FAIL per step) |
| Evidence freshness | Working: `zoni verify --save`, `zoni evidence` |
| Rattle backend | Working. `zoni build --backend rattle` compiles with Rattle at `-O3` (no proofs). `--proved` builds through Rattle's Bazel rules, and Rattle proves the executable free of undefined behavior and every generated function `#[never_panics]`. Core contracts become Rattle `ensures` clauses, and loop invariants go to Rattle as `proofs/Invariants.antt`: the ledger's `transfer` contract, the HTTP parser's loop contracts and TypeScript's `readLength` contract (restated exactly over the lowered integer types) are proved about the compiled code, and none of the planted mistakes is. Every conformance and example program builds proved and agrees with Node, the interpreter, C and `rustc` (`zoni diff --rattle --rattle-proved`). The `.zn` HTTP parser runs at 0.74× Rust unproved and 0.77× proved |

Run the whole suite with `cargo test`. It uses Node, Clang and Z3 (`ZONI_Z3`) when they are installed and skips what is missing.
