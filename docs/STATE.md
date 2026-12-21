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
| WS1 | Verification integrity: spec challenges, strict builds, evidence | `zoni challenge` (mutants plus Z3, E24); `zoni build --strict` and `--evidence` (E27), with partial correctness, termination, trap freedom and memory safety reported separately. Next: termination proofs (variants), evidence for `zoni verify --save` in the same schema |
| WS2 | Translation verification gaps | Rattle proves the compiled code, and number-lowering restatements are exact (E19). The open gaps are listed in TRUST.md |
| WS3 | TypeScript compatibility | `zoni analyze` scoreboard over a pinned corpus. Merged (E25): inferred return types, module-level literal constants, `Uint8Array<…>` type arguments, optional and default `number` parameters; 57 of 3138 corpus functions eligible |
| WS4 | Performance | Difference bounds, integer `Math.min`/`max`, exact ratio comparisons, checks omitted where Z3 proves them unreachable (E23), guarded integer entries for exported functions (E26). `bench/http` and `bench/sniff` |
| WS5 | Adoption | `zoni check/core/diff/verify/prove/build/run` exist. Node/Bun bindings and `zoni.toml` are not started |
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

1. `compat` follow-up (in progress): parse-time and strict-mode errors through oxc semantic checks, `@case -` in `zoni diff`, ZT0106 only on accepted functions.
2. Termination: `decreases` clauses for loops and recursion, proved by Z3, so termination is established beyond loop-free code (E27 reports it separately but only structurally).
3. One evidence schema for `zoni verify --save` and `zoni build --evidence`, and `zoni evidence` checking build evidence against the executable's hash.
4. TS compatibility: work the top blockers from the `zoni analyze` scoreboard (strings, arrays, objects, closures, classes).
5. Node/Bun native bindings, plus an end-to-end demo importing a compiled function into a TypeScript app.
6. A broad benchmark suite with distributions, verified and unverified results kept separate, and assembly comparisons.
7. Prover: callers of a function with a contract lose the facts inlining gave them (the `fieldMatches` contract, E24, left four exactness obligations in `valueStart` unknown). Combine contracts with inlining for small callees. Cache build-time trap proofs by evidence fingerprint (each unprovable function spends the whole 10M budget, E26).
8. `.zn`: generics, traits, pattern matching, ownership.
9. Bigger real workloads and demo projects: a JSON parser, a Git packfile reader, a B-tree.
10. Rerun `bench/sniff` and `bench/http` on an idle machine (the E23 numbers were taken under load).

## Next actions

See the backlog. The current commit and any open branches are given by `git log -1` and `git branch`. Background work (agents in worktrees under `~/.cache/zoni-wt-*` or `/tmp/zoni-wt-*`) is listed in the latest JOURNAL entry, if any.
