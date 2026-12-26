# Project state

A resumable snapshot for whoever picks the work up next, human or agent. After a context reset, read this file, then `docs/STATUS.md`, `docs/TRUST.md` and the latest entries of `docs/JOURNAL.md`, and continue from **Next actions**.

## Mission

TypeScript and `.zn` compiled to native code that competes with Rust and C++, with machine-checkable guarantees. The working rules:

- JavaScript number semantics by default: an ordinary `number` is never assumed to be an integer. Integer forms are used only where they are proved to preserve behavior.
- Never weaken tests, specs or required guarantees to get a pass.
- Never claim a proof covers more than its theorem.
- Never claim a speedup without a reproducible benchmark.
- Every change to verification, translation, ownership or optimization gets an independent adversarial review.
- Every confirmed defect gets a regression test.

## Workstreams

| # | Workstream | State |
| --- | --- | --- |
| WS1 | Verification integrity: spec challenges, strict builds, evidence | `zoni challenge` (mutants plus Z3, E24); `zoni build --strict` and `--evidence` (E27), with partial correctness, termination, trap freedom and memory safety reported separately. Termination through `decreases` measures proved by Z3 (E29). Four review rounds of that change also fixed older soundness defects: calls in contract clauses and values out of their type's range in clauses. E34's review fixed another: a callee's vacuous `ensures` proved the code before the call, and the executable read out of bounds. TypeScript `"decreases .."` directives over `number`, proved finite, integral and non-negative where they must decrease, never assumed (E32, after its adversarial review: measures are evaluated only under `--contracts` and never inside a clause). Next: evidence for `zoni verify --save` in the same schema |
| WS2 | Translation verification gaps | Rattle proves the compiled code, and number-lowering restatements are exact (E19). The open gaps are listed in TRUST.md |
| WS3 | TypeScript compatibility | `zoni analyze` scoreboard over a pinned corpus. Each file's module kind and early errors follow Node 26, including its type stripping and `package.json` reader. A whole-program walk checks agreement over 3,649 corpus files. Merged (E25): inferred return types, module-level literal constants, `Uint8Array<…>` type arguments, optional and default `number` parameters; 57 of 3138 corpus functions eligible |
| WS4 | Performance | Difference bounds, integer `Math.min`/`max`, exact ratio comparisons, checks omitted where Z3 proves them unreachable (E23), guarded integer entries for exported functions (E26), parameter facts as post-fixpoints with stated `requires` (E31), code after an inlined call checked under the callee's return condition (E34). `bench/http`, `bench/sniff` and `bench/params` |
| WS5 | Adoption | `zoni check/core/diff/verify/prove/build/run` exist. `zoni build --target node` builds a Node-API addon that Node and Bun both load, with a `.d.ts` (E28, two review rounds). `zoni.toml` and an end-to-end app demo are not started |
| WS6 | `.zn` language | Structs, slices, options, loops and contracts. Generics, traits and ownership are not started |
| WS7 | Portability | x86-64 Linux only. C, rustc-dialect and Rattle backends |
| WS8 | `zoni optimize --preserve-behavior` | Not started |

## First real workload

A binary-content heuristic from a private application is used as a read-only workload. Its code is never committed here. The independently written public equivalent is `examples/binary/sniff.ts`, benchmarked in `bench/sniff`.

- The loop index, counter and limit all lower to `i64`.
- The byte read is proved in bounds.
- `suspicious / limit > 0.12` becomes `25 * suspicious > 3 * limit`. This is derived from ranges by `compiler/codegen/src/ratio.rs`, not hardcoded.
- The rewrite is checked against IEEE division on all 8,394,752 pairs of the original's domain.
- `zoni diff` agrees with Node across every engine, including the proved Rattle build.

## Backlog (priority order)

1. Prover: the helper validator's `scan` keeps its checks, and so do the helpers it calls (E31, E34). What is left are three exactness obligations on its `f64` counters (`depth`, `values`): bound them in number lowering, or state invariants. Also: accept a caller's proved `requires` obligations when everything that proof assumed is established, even if the caller fails elsewhere.
2. Termination measures after E32: measures inferred for counting loops, with the obligations E32 lists; number lowering's range facts as loop-head facts for source proofs (most E32 measures need `"invariant i >= 0"` only for lack of them); a faster exact-integer to `Float64` conversion in the SMT encoding, which makes mixed measures time out.
3. One evidence schema for `zoni verify --save` and `zoni build --evidence`, and `zoni evidence` checking build evidence against the executable's hash.
4. TS compatibility: work the top blockers from the `zoni analyze` scoreboard (strings, arrays, objects, closures, classes).
5. An end-to-end demo importing a compiled addon into a TypeScript app; `zoni.toml`. The addon still writes `foo.c` next to the output, so a user's own `foo.c` is overwritten. Counterexample replay clamps slice elements to 0..255 whatever the element type (affects reports only).
6. A broad benchmark suite with distributions, verified and unverified results kept separate, and assembly comparisons.
7. Prover: callers of a function with a contract lose the facts inlining gave them (the `fieldMatches` contract, E24, left four exactness obligations in `valueStart` unknown). Combine contracts with inlining for small callees. Cache build-time trap proofs by evidence fingerprint (each unprovable function spends the whole 10M budget, E26).
8. `.zn`: generics, traits, pattern matching, ownership.
9. Bigger real workloads and demo projects: a Git packfile reader, a B-tree (the JSON validator is in, E30).
10. Rerun `bench/sniff` and `bench/http` on an idle machine (the E23 numbers were taken under load).

## Next actions

See the backlog. The current commit and any open branches are given by `git log -1` and `git branch`. Background work (agents in worktrees under `~/.cache/zoni-wt-*` or `/tmp/zoni-wt-*`) is listed in the latest JOURNAL entry, if any.
