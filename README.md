# Zoni

**Can an agent turn a TypeScript function into fast native code and show exactly which behavior it preserved?**

Zoni is a research compiler. It takes individual TypeScript functions that opt in with a `"use native"` directive, translates them into **Zoni Core** (a small language with a precisely defined meaning and a reference interpreter), and compiles Core to standalone native executables. Every result carries a record of what was proved, checked, tested, assumed or left unknown.

> Status: early research prototype. Nothing here is production ready. See [docs/STATUS.md](docs/STATUS.md) for what works today and [docs/JOURNAL.md](docs/JOURNAL.md) for the experiment log.

```typescript
// examples/packet/packet.ts
export function readLength(bytes: Uint8Array): number | undefined {
  "use native"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536
       + bytes[2] * 256 + bytes[3]
}
```

```sh
cargo build --release
zoni check examples/packet/packet.ts         # which functions are eligible, and why not
zoni core  examples/packet/packet.ts         # the Core translation
zoni run   examples/packet/packet.ts readLength hex:ffffffff   # 4294967295
```

## Layout

| Path | Contents |
| --- | --- |
| `compiler/core` | Core IR, types, effects, well-formedness checker, printer |
| `compiler/interpreter` | The reference interpreter: the executable definition of Core |
| `compiler/typescript` | Native eligibility checks and TypeScript → Core translation |
| `compiler/verification` | Effects, allocation budgets, contracts and evidence |
| `compiler/codegen` | Shared lowering and proof-justified optimizations |
| `backends/rattle` | Rattle + AnTT source generation (verified x86-64 Linux path) |
| `backends/c` | Development backend through Clang/LLVM (unverified) |
| `cli` | The `zoni` command |
| `tools/node-runner.mjs` | Runs the original TypeScript under Node for differential tests |
| `docs/` | Specification, TypeScript subset, diagnostics, trust model, journal |
| `examples/`, `tests/conformance` | Example programs and the conformance suite |

## License

Apache 2.0. Zoni is independent of Durango and usable on its own. The Rattle backend uses a pinned copy of [Rattle and AnTT](https://github.com/anthropics/rattle), which are not vendored here.
