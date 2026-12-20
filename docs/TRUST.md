# What a Zoni result depends on

Every claim Zoni makes is labeled **proved**, **checked at run time**, **tested**, **assumed** or **unknown**. This page lists what each part of the pipeline trusts today.

| Step | Status | Notes |
| --- | --- | --- |
| TypeScript parsing (oxc 0.163) | Assumed | A parser bug could change the program |
| TypeScript → Core translation | Tested | Differential tests against Node 26 (`zoni diff`). No proof yet |
| Core well-formedness | Checked | `compiler/core/src/check.rs` re-validates every module, independently of the frontend |
| Number lowering (f64 → i64, unchecked reads) | Tested | Interval analysis. Differential tests compare lowered and original Core. On the Rattle path, Rattle re-proves every bound the lowered code relies on |
| `.zn` parsing and lowering | Tested | Conformance and rejection suites. Ownership and borrow rules are enforced by the frontend; Core re-checks borrow shapes at calls |
| SMT proofs (`zoni prove`, Z3 5.5.0) | Proved, relative to the encoding | Symbolic execution of Core over mathematical integers (`compiler/prove`). Z3 and the encoding are trusted. Callee contracts are assumed at call sites and proved separately. Every refutation is replayed in the reference interpreter before it is reported as a bug. `f64` uses Z3's FloatingPoint theory plus an exact-integer shadow; `compiler/prove/src/fp.rs` checks every operation against the interpreter on about 8,000 edge-value cases (NaN, ±0, ±∞, subnormals, 2^53+1). Encoding gaps: slices of non-integers. Two independent adversarial reviews found seven encoding bugs and then three more false proofs (a `do … while` exit, a callee's ensures assumed past 2^53, a shadowed `undefined`). All are fixed and covered by `tests/soundness/` (journal E8, E11). The encoding has not been mechanically verified |
| Evidence freshness | Checked | `zoni evidence` compares fingerprints of each function's Core and its transitive callees with the saved ones |
| C backend | Tested | Unverified. Checked arithmetic and bounds are kept unless the type makes them redundant |
| Clang/LLVM | Assumed | Only for the C backend |
| Rattle backend | Proved (`--proved`): no undefined behavior, no panics, and translated contracts | `zoni build --backend rattle --proved` builds a `rattle_binary` with Rattle's Bazel rules. Rattle proves the generated crate and its standard library and checks a verdict. By Rattle's threat model, every run then has no undefined behavior (memory safety, in-bounds accesses, no data races) for any input, against its x86-64 and Linux models. Trusted: AnTT, Rattle's front end (`.rt` → MIR), its definitions and machine model, the `rattle` executable and Bazel. Every generated function, and each helper it calls, is `#[never_panics]`, which Rattle proves: a Core trap is always an `Err` value, never a panic. Core contracts are translated into Rattle `ensures` clauses, and loop invariants into `proofs/Invariants.antt` (`backends/rattle/src/contracts.rs`, tested, not verified), and Rattle proves them about the compiled code where its tactic can. Rattle checks every invariant it is given, so a translated invariant cannot make a false contract provable. The build report lists which. Otherwise not proved: that the code computes what Core says. That is tested (`zoni diff --rattle-proved`). Without `--proved`, `--backend rattle` has no guarantees |
| Platform | Assumed | x86-64 Linux, a stable and attached input buffer for the duration of a call, no resource exhaustion, and byte buffers shorter than 2^47 elements (the user address space). Number lowering relies on that bound to keep index arithmetic exact |
| Interprocedural specialization | Tested | Integer parameters for internal functions, from a fixpoint over all call sites; exported entries keep JavaScript number semantics |

A passing differential test is evidence on the tested inputs only. A Rattle proof applies only to its stated model and assumptions. A timeout is unknown.
