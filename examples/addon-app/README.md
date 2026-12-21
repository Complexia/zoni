# A TypeScript app with a Zoni addon

A small command-line app, written in TypeScript and run by Node or Bun, that validates JSON files. Its validator is [`examples/json/json.ts`](../json/README.md), a strict RFC 8259 validator over bytes. `zoni build` compiles that same file to a Node-API addon, as [`zoni.toml`](zoni.toml) says, and the app loads the addon when it is there. When it is not, the app imports `json.ts` itself and the JavaScript engine runs it. Both give the same answers: `compare.ts` checks that on the 9,562-case corpus of `examples/json`, whose expected answers `corpus.mjs` computed with `JSON.parse` behind a fatal `TextDecoder` and a depth limit of 256 that it enforces itself, and `cargo test` runs it (`addon_app` in `cli/tests/conformance.rs`).

| File | What it is |
| --- | --- |
| `zoni.toml` | Two outputs from `../json/json.ts`: the addon `build/json.node` (with `build/json.d.ts` and the build's evidence) and the executable `build/json`. Both strict |
| `validator.ts` | Chooses the engine: the addon if `build/json.node` loads, else the TypeScript. `ZONI_ENGINE=native` or `typescript` forces one |
| `app.ts` | `app.ts FILE...`: prints `valid depth N` or `invalid` per file; exits 1 if any file is invalid |
| `compare.ts` | The addon against the TypeScript on the corpus and on any files given |
| `bench.ts` | The addon against the TypeScript, and `JSON.parse` for context, on three deterministic workloads |
| `samples/` | A few valid and invalid files |

## Commands

From the repository root, with Node 26 (it runs `.ts` files directly) or Bun, Clang, and Z3 for the strict builds (`ZONI_Z3`, or `z3` on `PATH`):

```sh
cargo build --release
cd examples/addon-app
../../target/release/zoni build       # reads zoni.toml: builds `addon`, then `cli` (about 20 s each)
node app.ts samples/*.json             # native: 8 file(s), 3 valid, 5 invalid; ...
bun app.ts samples/*.json
ZONI_ENGINE=typescript node app.ts samples/*.json   # the same answers from the TypeScript
node compare.ts samples/*.json         # 9578 cases ...: the addon and the TypeScript agree on every one
build/json jsonDepth @samples/orders.json            # 4: the executable from the same zoni.toml
node bench.ts                          # the speedup table below
bun bench.ts
```

`zoni build` finds `zoni.toml` from any subdirectory too. `zoni build --name addon` builds only the addon. Without Z3 the strict builds fail, because the guarantees `json.ts` states (no traps, `panics never`, budgets, `jsonDepth`'s contract) cannot be established. `zoni build --no-strict --allow-weaker` builds anyway and says what it dropped. Without `--allow-weaker`, a flag that would drop a guarantee the file asks for is an error (docs/PROJECT.md).

Using the addon from TypeScript is one `require`:

```typescript
import { createRequire } from "node:module"
const { validateJson, jsonDepth } = createRequire(import.meta.url)("./build/json.node")
validateJson(new TextEncoder().encode('{"a": [1, 2]}'))   // true
```

An argument that is not a Uint8Array throws a TypeError with `code: "ZONI_ARG"` rather than being converted (docs/TRUST.md, the Node-API row).

## What the addon guarantees

The same as the executable built from `json.ts` (see [its README](../json/README.md)). Z3 proves every function free of traps after number lowering, so the C omits all of its bounds and overflow checks. The strict build establishes every stated guarantee, and `build/json.evidence.json` records what each rests on. Correctness against `JSON.parse` is tested, not proved. The addon's glue (argument checks, conversions, the shared-memory copy) is tested, not proved. Termination is not established.

## Speed

`bench.ts` generates its inputs from a fixed seed and prints their SHA-256, so every run on every host validates the same bytes. Each engine validates every document of a workload once per run, after one warm-up run, and the table gives the median throughput over 7 runs. Before timing, every engine must accept every document.

- **log lines**: 100,000 single-line log records of about 160 bytes each, one call per record (16 MB);
- **API responses**: 1,000 paginated responses of 40 to 160 items, half pretty-printed (about 80 MB);
- **one large file**: one 16 MB array of generated records.

On a 12-thread i7-10750H at load average 12–18 (a shared machine; compare ratios, not absolute figures), median MB/s:

| Workload | Node 26.8: addon | TypeScript | JSON.parse | addon / TypeScript | Bun 1.3.3: addon | TypeScript | JSON.parse | addon / TypeScript |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| log lines (100,000 × 160 B) | 306 | 380 | 73 | 0.80× | 193 | 398 | 63 | 0.49× |
| API responses (1,000, 81.7 MB) | 487 | 229 | 46 | 2.13× | 343 | 359 | 39 | 0.96× |
| one large file (17.0 MB) | 294 | 182 | 21 | 1.62× | 310 | 202 | 34 | 1.53× |

A second Node run gave 0.78×, 1.74× and 1.55×. Journal E33 has the details. In short: the addon is faster than the JIT-compiled TypeScript on the large file under both hosts (about 1.5×) and on the API responses under Node (about 2×), but not under Bun, whose JIT ran the TypeScript about as fast. On small documents it is *slower*: crossing the Node-API boundary (the call, the argument checks, finding the buffer's memory) costs more than validating 160 bytes, and a JIT-compiled loop pays none of that. An app that validates many small values gains nothing from this addon as it is. `JSON.parse` is listed for context only: it builds the values, decodes the UTF-8 first (with `TextDecoder`), and has no depth limit, so it does different work.
