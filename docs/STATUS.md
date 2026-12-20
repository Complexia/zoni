# Status

Last updated 2026-12-20.

| Component | State |
| --- | --- |
| Core IR, checker, printer | v0 working |
| Reference interpreter | v0 working, with traps, allocation counting and JS-style display |
| TypeScript frontend | v0 subset (see [TYPESCRIPT_SUBSET.md](TYPESCRIPT_SUBSET.md)) |
| Number lowering | Working: intervals, guards, loops with threshold widening, retyping of locals and returns |
| Differential testing | `zoni diff` across Node, Core, lowered Core and native |
| C backend → native executable | Working, unverified |
| Rattle backend | Waiting on the Rattle bootstrap |
| Effects, allocation budgets | Working: `zoni verify`, call-path diagnostics, evidence report |
| Contracts (`requires`/`ensures`) | Parsed; run-time checks and Z3 next |
| `.zn` frontend | Not started |

Run the whole suite with `cargo test` (it uses Node and Clang when they are installed).
