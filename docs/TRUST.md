# What a Zoni result depends on

Every claim Zoni makes is labeled **proved**, **checked at run time**, **tested**, **assumed** or **unknown**. This page lists what each part of the pipeline trusts today.

| Step | Status | Notes |
| --- | --- | --- |
| TypeScript parsing (oxc 0.163) | Assumed | A parser bug could change the program |
| TypeScript → Core translation | Tested | Differential tests against Node 26 (`zoni diff`). No proof yet |
| Core well-formedness | Checked | `compiler/core/src/check.rs` re-validates every module, independently of the frontend |
| Number lowering (f64 → i64, unchecked reads) | Tested | Interval analysis. Differential tests compare lowered and original Core. On the Rattle path, Rattle re-proves every bound the lowered code relies on |
| C backend | Tested | Unverified. Checked arithmetic and bounds are kept unless the type makes them redundant |
| Clang/LLVM | Assumed | |
| Rattle backend | Planned | Rattle proves memory safety, absence of overflow and bounds violations, and the generated contracts against its x86-64 model. Its frontend (`.rt` → MIR) is trusted (see Rattle's threat model) |
| Platform | Assumed | x86-64 Linux, a stable and attached input buffer for the duration of a call, no resource exhaustion |

A passing differential test is evidence on the tested inputs only. A Rattle proof applies only to its stated model and assumptions. A timeout is unknown.
