# Zoni

**Can an agent turn a TypeScript function into fast native code and show exactly which behavior it preserved?**

Zoni is a research compiler. It takes individual TypeScript functions that opt in with a `"use native"` directive, translates them into **Zoni Core** (a small language with a precisely defined meaning and a reference interpreter), and compiles Core to standalone native executables. Every result carries a record of what was proved, checked, tested, assumed or left unknown.

It also has `.zn`, a small systems language with contracts for code agents maintain ([docs/ZN.md](docs/ZN.md)). It lowers to the same Core. `zoni prove` checks contracts in both languages with Z3, including exact IEEE-754 `number` semantics for TypeScript. It replays every counterexample in the interpreter before calling it a bug. See [examples/ledger](examples/ledger) for a proved credit transfer and three planted mistakes.

> Status: early research prototype. Nothing here is production ready. See [docs/STATUS.md](docs/STATUS.md) for what works today and [docs/JOURNAL.md](docs/JOURNAL.md) for the experiment log.

```typescript
// examples/packet/packet.ts
export function readLength(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0 && result <= 4294967295 && Math.floor(result) === result)"
  "ensures bytes.length >= 4 || result === undefined"
  "ensures bytes.length < 4 || (result !== undefined && result === bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3])"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536
       + bytes[2] * 256 + bytes[3]
}
```

```sh
cargo build --release
zoni check examples/packet/packet.ts         # which functions are eligible, and why not
zoni analyze path/to/project/src             # every function, as if it had "use native": what blocks the rest
zoni core  examples/packet/packet.ts         # the Core translation
zoni run   examples/packet/packet.ts readLength hex:ffffffff   # 4294967295
zoni prove examples/packet/packet.ts         # needs z3 (or ZONI_Z3=/path/to/z3): readLength proved;
                                             # the signed variant refuted with bytes bf 43 23 e7 → -1086118937
zoni prove examples/ledger/transfer.zn
zoni challenge examples/packet/packet.ts     # plants mistakes in readLength: the contract rejects all 44
zoni build --strict --evidence ev.json examples/ledger/transfer.zn -o transfer
                                             # fails unless every stated guarantee is proved; ev.json says
                                             # what was established about each function, and by what

# With a bootstrapped Rattle checkout (ZONI_RATTLE) and Bazel (ZONI_BAZEL):
zoni build --backend rattle --proved examples/packet/packet.ts -o packet   # Rattle proves it free of undefined behavior
```

`./demo.sh` rebuilds Zoni and checks each headline claim end to end (native output, proofs, refutations, planted mistakes, engine agreement, stale evidence). It prints PASS or FAIL per step and exits nonzero on any failure. `./demo.sh --bench` also runs the HTTP header benchmark.

## Layout

| Path | Contents |
| --- | --- |
| `compiler/core` | Core IR, types, effects, well-formedness checker, printer |
| `compiler/interpreter` | The reference interpreter: the executable definition of Core |
| `compiler/typescript` | Native eligibility checks and TypeScript → Core translation |
| `compiler/zoni` | The `.zn` frontend: parser, typing, ownership checks, lowering to Core |
| `compiler/verification` | Effects, allocation budgets, evidence reports and fingerprints |
| `compiler/prove` | SMT proofs (Z3) of contracts and trap freedom, with counterexample replay |
| `compiler/codegen` | Shared lowering and proof-justified optimizations |
| `backends/rattle` | Core → Rattle (Rust dialect). Panic-free: every trap is an explicit error. Builds with Rattle (`zoni build --backend rattle`, with `ZONI_RATTLE` set to a bootstrapped Rattle checkout) or as plain Rust with `rustc` (`--backend rust`). `zoni diff --rattle` / `--rust` compare them with every other engine |
| `backends/c` | Development backend through Clang/LLVM (unverified) |
| `cli` | The `zoni` command |
| `tools/node-runner.mjs` | Runs the original TypeScript under Node for differential tests |
| `docs/` | Specification, TypeScript subset, diagnostics, trust model, journal, [compatibility scoreboard](docs/COMPATIBILITY.md) |
| `corpus/` | Pinned open-source TypeScript projects for `zoni analyze` (fetched, not vendored) |
| `examples/`, `tests/conformance` | Example programs and the conformance suite |

## License

Apache 2.0. Zoni is independent of Durango and usable on its own. The Rattle backend uses a pinned copy of [Rattle and AnTT](https://github.com/anthropics/rattle), which are not vendored here.
