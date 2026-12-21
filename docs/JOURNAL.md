# Experiment journal

Each entry records the hypothesis, what was built, the exact command, the result and the decision. Rejected ideas stay here with the evidence behind them.

## 2026-12-20 · E1: Faithful translation of the four-byte reader

**Hypothesis.** A small Core with explicit JavaScript intrinsics can express `readLength` and the signed-shift mistake exactly, and a reference interpreter can reproduce Node's results.

**Built.** Core IR and checker, reference interpreter, oxc-based TypeScript frontend, and `tools/node-runner.mjs`.

**Result.** `zoni run examples/packet/packet.ts readLength hex:ffffffff` prints `4294967295`. The `(b0 << 24) | …` variant prints `-1`, matching Node. Short inputs give `undefined`.

**Decision.** Keep TypeScript's static types out of the evidence. `bytes[i]` is modeled as `Option<u8>`, because that is its run-time behavior.

## 2026-12-20 · E2: Proof-justified number lowering

**Hypothesis.** A flow-sensitive interval analysis can turn the reader's double arithmetic into exact integer arithmetic without changing behavior, and prove its element reads in bounds from the `length < 4` guard.

**Command.** `zoni core --lower examples/packet/packet.ts`

**Result.** All four reads are proved in bounds. The return range is `[0, 4294967295]`, and the body becomes `i64` arithmetic on `bytes[k] as i64`. Loop counters in the conformance suite become `i64`. Accumulators that can grow past 2^53 stay `f64`, which is correct: beyond 2^53 a double stops counting exactly. Threshold widening (byte, 16-bit, 32-bit and 2^53 boundaries) was needed so that `adler32` and `fnv1a` keep 32-bit ranges through their loops.

**Bug found by differential testing.** `9007199254740991 / 6` printed `…165.3` instead of Node's `…165.2`. Two shortest digit strings are equally close, and ECMA-262 picks the even one. Rust's shortest formatting does not. Fixed in the interpreter, with a regression case. The C runtime gets this right because `printf` rounds the exact binary value half-to-even.

## 2026-12-20 · E3: Standalone native executable (C backend via Clang/LLVM)

**Command.** `zoni build examples/packet/packet.ts -o out/packet && ./out/packet readLength hex:ffffffff`

**Result.** `4294967295`. The executable links only libc and libm. It has no JavaScript engine. `zoni diff --native` agrees with Node, Core and lowered Core on all generated conformance cases (about 6,700 per run). With Clang 22.1.8 at `-O2` on x86-64, `readLength`'s body compiles to:

```asm
cmp    rsi, 0x4
jge    valid
xor    eax, eax        ; None
xor    edx, edx
ret
valid:
mov    edx, DWORD PTR [rdi]
bswap  edx
mov    al, 0x1         ; Some
ret
```

This is the same shape as the Rust and C++ result on Apple Silicon in the proposal (length check, error path, one load, one byte reversal). Getting there needed a small change. The C backend first kept a `test rsi, rsi; js` check for `len as i64`. The Core slice invariant (at most 2^53 − 1 elements) makes that check redundant, so the backend now omits it.

**Caveat.** This compares emitted code for one function. It measures no throughput. The C backend is unverified.

## 2026-12-20 · E4: The hidden allocation (the opening demonstration)

**Hypothesis.** Call-graph effect inference with witness paths can catch an allocation that a correct-looking change introduces one call below the function that promised `allocations 0`, and can point at the exact operation.

**Built.** Contract directives in TypeScript (`"allocations 0"`, `"effects {}"`, `"panics never"`, `"requires …"`, `"ensures …"`, which are valid TypeScript and ignored at run time), `compiler/verification` (effect inference, structural allocation bounds, trap-site analysis, evidence reports), and `zoni verify`.

**Result.** See `examples/http/README.md`. The case-insensitive attempt that copies with `slice` passes 272 differential cases and is rejected with `ZV0102`. The diagnostic names `buf.slice(at, at + name.length)` and the path `valueStart → fieldMatches → slice`, and suggests `subarray`. The in-place repair verifies and still agrees with Node. Native builds count 1 allocation and 0 allocations respectively.

**Observed friction.** `ZT0302` forces `?? 0` on element reads that the bounds check already protects, because the interval analysis does not track relations between parameters (`at + k < buf.length`). Candidate fix: relational facts of the form `x + c < len(s)`.

## 2026-12-20 · E5: Credit transfer in `.zn`, proved with Z3

**Hypothesis.** A small systems language with contracts next to the signature, plus symbolic execution into SMT, can prove a credit transfer correct (conservation, recipient overflow rejected, accounts unchanged on failure, no traps, no allocation) and catch the plan's three planted mistakes with diagnostics an agent can act on.

**Built.** The `.zn` frontend (`compiler/zoni`), the prover (`compiler/prove`: Core → SMT-LIB over mathematical integers, with merging at joins, loop cuts at invariants, modular calls to functions with contracts, inlining otherwise, small-model counterexamples and replay in the interpreter), `zoni prove`, and integration into `zoni verify`.

**Result.** `examples/ledger/transfer.zn` proves completely: 3 overflow sites and 6 postconditions in `transfer` (one of them implied by the frontend), and every obligation in its scalar driver. `zoni verify` reports `effects mutate(from), mutate(to)`, `allocations 0` and no reachable traps, all proved. The three mistakes:

| Mistake | Caught by | What the agent sees |
| --- | --- | --- |
| The memo helper copies the memo (`memo.to_vec()`) | Allocation budget | `ZV0102` at `memo.to_vec()`, path `transfer → memo_ok → to_vec` |
| The recipient is never credited | Postcondition 2 (conservation) | `ZP0001`: counterexample `from.balance = 1000, to.balance = 1000, amount = 1`, replay "postcondition violated", the final account states |
| A disabled feature flag rejects every transfer | Postcondition 1 (`success iff ...`) | `ZP0001`: counterexample `from.balance = 1, to.balance = 0, amount = 1`, "returned `Err(TransferError.InsufficientFunds)`", the `return` that ran |

The same prover handles loops when given invariants. `tests/conformance/zn_loops.zn` proves FNV-1a (bounds and conversions), a byte sum bounded by `255 * len`, a search, integer square root by binary search (14 obligations including nonlinear invariants), and a clamped add. A deliberately invariant-free counter is reported **unproved**, not refuted: the solver's model does not reproduce in the interpreter, and the report says an invariant is missing.

**Caveat.** The encoding is trusted (see `docs/TRUST.md`). `f64` is not encoded, so TypeScript functions currently get their evidence from interval analysis and differential tests, not from Z3.

## 2026-12-20 · E6: Fresh agents repair the planted mistakes from diagnostics alone

**Setup.** For each mistake, a fresh agent got one file (with the "planted mistake" header removed), a wrapper for the `zoni` binary, and the rules: do not change the contract, signatures or types; do not read the compiler's source, docs or examples. The agents used the same model as the implementer, with no other context.

**Result.** All three repaired their file in two `zoni verify` runs (one to see the failure, one to confirm the fix), with 2–3 tool calls each:

| Mistake | Repair |
| --- | --- |
| Allocating helper | Replaced `let copy = memo.to_vec(); copy.len() <= MAX_MEMO` with `memo.len() <= MAX_MEMO` |
| Omitted credit | Added `to.balance += amount` |
| Rejects every transfer | Removed the `TRANSFERS_ENABLED` constant and its guard. Its reason: the contract leaves no room for a kill switch |

**What the agents said was missing.** All of it has been addressed:
1. The effects row said `none` while the contract declared `mutate(..)`, and it said `proved` while the allocation budget was violated. It now lists `mutate(from), mutate(to)` and marks an undeclared `alloc` as violated.
2. A refutation should say what happened. Replays now report the returned value as `Err(TransferError.InsufficientFunds)`, the `return` that ran and the final values of `&mut` parameters.
3. "1 of 6 obligations" did not match the 5 written clauses. Implied clauses are now labelled `(implied)` and not counted as written. Clauses are numbered as "ensures clause N".
4. `r.unwrap_or(0)` on a `Result` type-checked. `Result` now offers only `is_ok`, `is_err` and `unwrap_err`.
5. An empty memo printed as `hex:`. It now prints `hex: (empty)`.

**Stale evidence.** `zoni verify --save` writes fingerprinted evidence, and `zoni evidence` checks it. Editing `memo_ok` makes `memo_ok` stale, and makes `transfer` and `outcome` stale through their callee. Reformatting changes nothing.

## 2026-12-20 · E7: HTTP parser benchmark and interprocedural specialization

**Hypothesis.** The header scanner compiled from TypeScript can run in the same class as Rust and C++, and `.zn` can match them while being fully proved.

**First result.** `.zn` → native ran at 0.71× Rust's time, and every one of its 69 obligations is proved (no traps, no allocations). TypeScript → native ran at 6.35× Rust, about 2× slower than Node. The generated C showed why: every `number` parameter stayed a `double`, so every `buf[i]` went through a JavaScript integer-index check. Node's JIT speculates integers and wins.

**Change.** The number pass now specializes internal functions. It starts optimistic: every `f64` parameter of a non-exported, non-recursive function is assumed to be an exact integer. It then iterates until the assumed ranges equal the ranges observed at every call site (sound by induction on call depth, since exported entries assume nothing), and specializes nothing if that never happens. Exported functions that are also called internally get an internal clone (`name.internal`) for those calls, so the exported entry keeps full number semantics. Two supporting changes:
- Guard refinement now handles `x + c < e`, as in `for (let i = from; i + 1 < buf.length; i++)`.
- Slice lengths on x86-64 are bounded by 2^47 (the user address space), so sums of a few indices and lengths stay exact. This is a platform assumption, recorded in `docs/TRUST.md`.

**Result.** TypeScript → native: 432 ms, 1.16× Rust, 3.0× faster than Node on the same source (`bench/http/README.md`). All 9 TypeScript conformance and example programs still agree with Node on every differential case, with no mismatches. A new `tests/conformance/specialize.ts` covers the edges: `-0` through an identity function, fractional results from integer arguments, an exported function also called internally, and a parameter that is arbitrary at one call site.

**Prover note.** Writing `headers.zn` showed the expected discipline. A loop inside a callee needs that callee to have a postcondition, because inlining havocs the loop. Adding three one-line `ensures` clauses took `value_start` and `content_length_of` from unproved to proved. A related fix: "no reachable traps" now also requires the loop-invariant and callee-precondition obligations to be proved, since trap proofs assume them.

## 2026-12-20 · E8: Independent adversarial review of the prover

**Setup.** A fresh agent, using the same model, with no shared context, was asked to make the prover report **proved** for something false. It got the repository and the built binary.

**Result.** It found seven soundness bugs. Each produced a false "proved" or a false "no reachable traps":

| # | Bug | Fix |
| --- | --- | --- |
| 1 | Calls inside contract clauses assumed the callee's `ensures` on every path (reach `true`) and never checked its `requires` | Contract expressions run under the real path condition. Callee preconditions become obligations |
| 2 | `&mut` writes inside `and`/`or`/`if`-expressions were applied unconditionally | Snapshot the environment per branch and merge with `ite` |
| 3 | A modular call assumed the callee's `ensures` even when its `requires` failed | Assume `(=> (and reach requires) ensures)` |
| 4 | A loop condition that writes through `&mut` was not havocked | Add the condition's writes to the havoc set |
| 5 | "No reachable traps" ignored callee preconditions | Fixed earlier (E7) |
| 6 | `i64::MIN % -1` was not an obligation | Added for signed `%` |
| 7 | Contract clauses were not checked for well-definedness (`result.unwrap()` on `None`, `d[3]` out of bounds, a lossy `as`) | `WellDefined` obligations for every trap a clause can hit |

The lower-severity findings were also addressed:
- `rd(&s, g(&mut s))` and `v += bump(&mut v)` left the order of effects implicit. Both are now `ZN0205`.
- `-128` as an `i8` literal in a contract was rejected. Negative literals now fold.
- `unchanged(s)` on a struct with an `Option` field produced invalid Core. It now compares options structurally, and types it cannot compare get `ZN0102`.
- Counterexample classification:
  - A replay that fails with a *different* failure (an earlier trap, say) no longer counts as a refutation of this obligation. It is reported as unproved, with the failure that happened instead.
  - If the minimized model does not reproduce, the original model is replayed.

**Regression tests.** Each repro is in `tests/soundness/` with a per-function expectation (`proved`, `refuted` or `unproved`), checked by `soundness_regressions`. The frontend repro is `tests/reject/zn_sibling_write.zn`.

**Lesson.** All seven bugs were in path handling: what holds where, and which writes happen on which path. The ledger, `headers.zn` and the loop suite never exercised these paths, so none of them caught the bugs. Adversarial review found them in one pass. It should be repeated after any change to the encoding.

## 2026-12-20 · E9: Z3 evidence for TypeScript numbers

**Hypothesis.** TypeScript contracts can be proved or refuted under exact JavaScript number semantics, fast enough for byte-level code.

**Encoding.** `number` is an IEEE-754 binary64 term (`Float64`). JavaScript's conversions are written out: `ToInt32`/`ToUint32`, integer-indexed reads (where `-0` reads element 0), `subarray` clamping, `%` as exact `fmod` (IEEE remainder corrected by one divisor), and `Math.min`/`max` with NaN propagation and `-0 < +0`. A unit test runs every operation on 25 edge values (NaN, ±0, ±∞, subnormals, 2^53+1, …) and compares each result with the interpreter bit for bit: about 8,000 checks.

**First result.** Everything encoded, but the four-byte reader timed out. Every byte went through a bit-blasted int→float conversion and float multiplication.

**Change.** A value that is provably an exact integer is kept in linear integer arithmetic:
- The value has a static interval within ±2^53.
- It is never `-0`.
- It may be NaN behind a boolean flag, which is how an out-of-range `bytes[i]` reads.

`+ - * %` stay exact when the interval allows and no `-0` can arise. For example, a product with a possibly negative factor that can be zero falls back to floats. Results of bitwise operations keep their bit-vector form, so `(b0 << 24) | (b1 << 16) | …` never crosses Z3's weak `int2bv` bridge. Two more changes support this:
- Obligations are solved against their cone of influence first. The full context is used only if the slice is satisfiable.
- An obligation that is a conjunct of its own path condition is discharged without the solver.

**TypeScript narrowing.** `result !== undefined && result >= 0` did not type-check. The frontend now narrows `const` bindings and `result` after `!== undefined` / `=== undefined` tests, in `&&`, `||`, `?:`, `if`, and after an `if (x === undefined) return`.

**Result** (`tests/soundness/ts_numbers.ts`):

| Function | Claim | Result |
| --- | --- | --- |
| `readLength` | 4+ bytes give an integer in [0, 2^32−1]; fewer give `undefined` | proved |
| `readLengthSigned` | the same with `\|` and `<<` | refuted: `bytes = bf 43 23 e7` returns −1086118937 |
| `mid(lo, hi)` | `lo <= result <= hi` | refuted: `lo = hi = −∞` returns NaN |
| `clampByte(x)` | result in [0, 255] | refuted: `x = NaN` passes both guards |
| `clampByteFixed` | the same with `!(x >= 0)` | proved |
| `doubled` | even, after early-return narrowing | proved |
| `1 / (bytes[0] * -1)` | never −∞ | not proved (unknown: FP division). The integer shortcut would have wrongly proved it, because `0 * −1` is `−0` |

**Caveats.** FP division and products of arbitrary doubles are bit-blasted and often time out. TypeScript has no loop-invariant syntax, so loops over `number` counters lose their facts.

**Follow-up: loops.** TypeScript loops now take `"invariant <expr>"` directives at the top of the body, which are valid, inert TypeScript. A loop-carried `number` that enters as an exact integer is havocked as an exact integer. Two kinds of new obligations make that sound: "the number stays an exact integer" on sums, differences and products that could pass 2^53, and on any back edge that brings a float. With these:

| Function | Result |
| --- | --- |
| A byte sum with `"invariant s >= 0 && s <= 255 * i"` and `requires bytes.length <= 1000000` | 9/9 obligations proved |
| `indexOf` with `bytes[result] === b` | proved in 0.3 s |
| FNV-1a written with `*` instead of `Math.imul` | not proved: the exactness obligation fails, because `(h ^ b) * 16777619` reaches 2^56, which JavaScript rounds |

A small-range integer (such as a byte) becomes a float through a case split over literals instead of an integer-to-float circuit. That made the `indexOf` comparison against a `number` parameter instant.

## 2026-12-20 · E10: A second backend, ready for Rattle

**Design.** `backends/rattle` emits Rattle's Rust dialect (`#![dialect(Rust)]`). The generated code never panics:
- Every Core trap is an explicit `Err(Trap::…)` propagated with `?`. That covers `checked_*` arithmetic, `get` for indexing, `try_from` for conversions and explicit shift-range checks.
- The call depth is a parameter, so the interpreter's limit holds without a global.
- The JavaScript conversions are the interpreter's own `js.rs`, included verbatim.

This design means a trap is reported by kind and a batch of calls survives one. It also means the code can move to a proved Rattle build, where every panicking operator would be a proof obligation, without changing shape.

**Testing before Rattle exists here.** Without the attribute, the text is ordinary Rust. `zoni diff --rust` builds it with `rustc -O -C panic=abort` and adds it as an engine.

**Result.** Every conformance and example program, in TypeScript and `.zn`, has 0 mismatches across Node, the interpreter, lowered Core, the C backend and the Rust build. That covers 200 to 1,600 cases per file, including the HTTP parsers, the ledger, numbers and specialization. The one bug found was a local slice that borrowed a local vector but was annotated with the function's lifetime. It was a compile error, not a miscompilation.

**Still open.** Building with Rattle itself needs the finished bootstrap and the standard library's `.rti` files, which come from Bazel.

## 2026-12-20 · E11: Second adversarial review

**Setup.** A fresh agent with no shared context attacked the IEEE `f64` encoding, the exact-integer shadow, solver slicing, narrowing and the TypeScript loop invariants. It found three false **proved** results and one class of misattributed **refuted** results. Each one is now a test in `tests/soundness/ts_review2.ts`.

| Finding | Cause | Fix |
| --- | --- | --- |
| Anything after a `do … while` with no `break` in the body was proved vacuously | `do B while (c)` lowers to a loop whose *step* is `if (!c) break`, and the prover discarded breaks from the step. Every path after the loop then had a false path condition | Breaks in the step are loop exits. A `continue` in the step returns to the head, as in the interpreter. The number-lowering analysis had the same gap for `continue` |
| A caller proved `addSix(2^53) === 2^53` | A callee's ensures is only assumed at a call, so its obligations were dropped, including "stays an exact integer". With an exact-integer argument, `x + 6` was computed with mathematical integers and clipped. The callee had proved the clause in IEEE arithmetic | While a callee's ensures is assumed, a sum that could pass 2^53 is computed in floating point, matching what the callee proved. Clipped ranges can no longer be empty |
| `const undefined = 7; if (x === undefined) return 0; return x` was proved non-`undefined` | The narrowing test matched the name `undefined` without checking whether a local shadows it | It checks for shadowing, as identifier lowering already did |
| A counterexample for clause 2 was reported as refuting clause 1. An input that broke an invariant on entry was reported as refuting its preservation | Replay matched any postcondition or invariant failure in the function | Replay now matches the clause's span. The interpreter tells an invariant that is false on entry from one that is not preserved |

**What held up.** The review also tried and failed to break:
- `-0` through products, remainders, `Math.abs`, `Math.min` and `Math.trunc`, and indexing with `-0`.
- `ToInt32` and `ToUint32` at the edges, fractional and negative `subarray` arguments, and NaN through comparisons.
- Loop havoc across `continue` and nested loops.
- Narrowing through `&&`, `||`, `!`, `?:` and early exits.
- Slicing and the syntactic conjunct check.

It also ran every SMT dump through Z3 section by section and found no sort or declaration errors.

**Lesson.** Two of the three false proofs came from parts of the pipeline the obligation logic never sees: a lowering detail (where `do … while` puts its test) and an assumption boundary (a callee's contract). Both were found by giving the attacker the semantics rather than the implementation.

## 2026-12-20 · E12: Built by Rattle

**Setup.** Rattle's bootstrap reached stage 2 after about seven hours on this machine. `zoni build --backend rattle` now drives Rattle's own steps, with no proofs:
- `bodies` writes the crate's MIR.
- `object -O3` optimizes it together with the standard library's bodies, so library code can be inlined.
- `link --unproved` links the result.

The standard library is compiled at O3 once per compiler, in about four minutes, and cached under `~/.cache/zoni`. `zoni diff --rattle` adds the result as an engine.

**First try.** The generated code compiled unchanged. It had been tested only through `rustc`, and the only change Rattle needed beforehand was replacing `static mut` with an atomic counter. `readLength ff ff ff ff` printed 4294967295.

**Agreement.** Every conformance and example program, 16 files and 11,650 cases, gives 0 mismatches across Node, the interpreter, lowered Core, C, `rustc` and Rattle.

**Speed** (HTTP header benchmark, 2M parses):

| Build | vs Rust |
| --- | --- |
| `.zn` → Rattle, `-O3` | 0.75× (the same as the C backend) |
| TypeScript → Rattle, `-O3` | 1.89× |
| `.zn` → Rattle, baseline code generator | about 230× |

The TypeScript gap comes from the JavaScript number helpers at the exported boundary, which LLVM inlines and Rattle's optimizer does not always inline.

**Still open.** A proved build. Rattle's Bazel rules prove a `rattle_binary` and its library before linking, and `zoni build --backend rattle --proved` writes such a module. That needs the finished `build/rattle`, and Rattle's automatic proofs may not yet cover all of the generated code.

## 2026-12-20 · E13: Proved by Rattle

**Setup.** The bootstrap finished after 359 minutes, with stages 4 and 5 byte-identical. `zoni build --backend rattle --proved` writes the generated crate into one Bazel module, cached under `~/.cache/zoni`, as a `rattle_binary` with `o3 = True`, and runs `bazel build`. Rattle proves the crate and every library crate below it, checks the typing, links the theorems into a verdict, and only then emits the executable.

**First build.** Proving `core`, `os`, `access`, `heap`, `global`, `alloc` and `std` took 21 minutes with the stage 2 compiler and 8.6 minutes with the final one. After that, Bazel caches the library and a proved build of a Zoni program takes about 10 seconds. The generated code needed no changes: Rattle's automatic proofs covered all of it, including the `Result`-based trap handling, the labeled loops and the JavaScript number conversions.

**Agreement.** Every conformance and example program, 16 files and 11,650 cases, builds proved. Each one gives 0 mismatches across Node, the interpreter, lowered Core, unproved Rattle and proved Rattle (`zoni diff --rattle --rattle-proved`).

**Speed.** The proved `.zn` HTTP parser takes 294 ms for 2M parses, about 0.8× Rust. Unproved it takes 272 ms. The proved TypeScript build takes 680 ms.

**What the proof says.** Rattle's threat model promises that every run of a verified executable has no undefined behavior, for any input and any thread schedule. That covers memory safety, in-bounds accesses and no data races, against its x86-64 and Linux models. Its trusted base is AnTT, Rattle's front end, its definitions, its machine model, the unverified `rattle` executable and Bazel. The proof does not say that the code computes what Core computes; Zoni tests that and does not prove it. Nor does it say the code never panics. The generated code avoids panicking operations by construction, but `main` has no contract yet.

**Next.** `#[never_panics]` on the generated functions, so the absence of traps becomes part of Rattle's theorem. Then Core contracts translated to Rattle `ensures` clauses, so that a contract Z3 proves about Core is also proved about the machine code.

## 2026-12-20 · E14: Never panics, proved

**Change.** In the Rattle flavor, every generated function (`zf_*`) carries `#[never_panics]`, and so does each helper it can call: the JavaScript conversions, the float-to-integer casts and the allocation counter. Rattle then has to prove that no path through them panics.

**What Rattle found.** On the first run, 12 of the 17 programs failed to prove, with these goals:

| Goal | Where | Fix |
| --- | --- | --- |
| `zd + 1` may overflow | Every call (the depth counter) | `zd.saturating_add(1)`. The callee rejects depth 1000, so it never saturates |
| `&buf[lo..hi]` may be out of range | `subarray` | `buf.get(lo..hi).ok_or(Trap::Oob)?`. `relative_range` keeps the range in bounds, but that is the helper's property and has no contract |
| `t[k]` in a closure may be out of range | Integer-index reads | `match integer_index(..) { Some(k) => t.get(k).copied(), None => None }` |
| `&v[..]` | Vectors passed as slices | `v.as_slice()` |

None of these could panic in practice: each was guarded by an invariant that the C backend and `rustc` builds also rely on. But in each case the guarantee lived in an untyped invariant, not in the code. After the fixes, all 17 programs (11,650 cases) prove `#[never_panics]` and agree with every other engine. A planted `x[0]` in a `#[never_panics]` function fails the build with the exact goal, so the attribute is enforced.

**Cost.** The unproved Rattle build is unchanged at 0.74× Rust. The proved `.zn` HTTP parser moved from 0.81× to 0.94×. A proved binary is compiled whole by its verdict, so its code differs from the `-O3` build; the slowdown is not yet explained.

**What a proved build now says.** For every input, the executable has no undefined behavior, and every compiled Core function returns a value or a trap as an `Err`, never a panic. Rattle checks this against its x86-64 model with its usual trusted base. What remains tested rather than proved is that the value is the one Core computes.

## 2026-12-20 · E15: Contracts proved twice, on Core by Z3 and on the machine code by Rattle

**Question.** Z3 proves a contract about Core, but the shipped executable comes from generated code through Rattle. Can the same contract be proved about that code?

**Design.** `backends/rattle/src/contracts.rs` translates a Core contract into Rattle `ensures` clauses in AnTT:
- Every integer becomes an `ℤ` (`pos n` for an unsigned one), so `old(from.balance) - amount` stays exact.
- A clause holds in the `Ok` branch of the generated `Result<T, Trap>`, assuming the translated `requires`.
- In-out parameters become `p.old` and `p.new`, and slices become `length s.now`.
- `is_some` and `unwrap` split on the option.
- Definedness follows Core's evaluation order. `unwrap` of `None` and a conversion that does not fit make a clause false, unless `and`, `or` or a conditional skips them.
- Rattle proves functions one at a time, so a helper whose body is `return e` also gets `result == e`. Z3 inlines such helpers instead.
- A clause with a call, division, a float or a slice's contents is not translated, and neither is the contract of a function with a loop, since its invariants would have to be AnTT proofs.

`--proved` writes the clauses, turns on Rattle's default tactic and builds. If Rattle cannot prove a function's contract, those clauses are dropped and the build is retried, so the binary is always proved free of undefined behavior and panics. The report says which contracts carried over.

**Result.**

| Program | Rattle, about the compiled code |
| --- | --- |
| `examples/ledger/transfer.zn` | all 6 ensures clauses proved: conservation of credits, success iff funds and room and a short memo, the debit, `unchanged` on failure, and the ids |
| `omitted-credit.zn`, `rejects-all.zn` | not proved (Z3 refutes both) |
| `allocating-helper.zn` | not proved: the helper is no longer a one-line body and has no contract, so Rattle, which proves each function on its own, knows nothing about it. Z3 inlines the helper and finds the hidden allocation instead |
| `contract_well_defined.zn` | `result.unwrap() == 0` on `None` and `(x as u8) as u64 == x` are not proved |

Across the soundness tests, no clause that Z3 refutes is proved by Rattle.

**A bug the cross-check caught.** The first translation treated `unwrap` of `None` and narrowing casts as total. Rattle then "proved" `result.unwrap() == 0` for a function that returns `None`. Comparing Rattle's verdicts with Z3's on the soundness suite exposed this before it shipped. Definedness is now translated explicitly.

**Trust.** A clause Rattle proves is a theorem about the machine code, against Rattle's model, with Rattle's trusted base. Its meaning as the Core clause rests on the translator in `contracts.rs`, which is about 300 lines, tested but not verified. Two independent checkers that agree, Z3 on Core and AnTT on the compiled code, make a translation or encoding bug in either less likely to go unnoticed.

## 2026-12-20 · E16: Third adversarial review (the Rattle backend)

**Setup.** A fresh agent attacked the claim that "Rattle proved a function's contract" means its Core contract holds. It wrote 31 false contracts, covering:
- Option splits and short-circuit `unwrap`;
- signed values and exact subtraction;
- `old` against new on `&mut`, and `requires` that read entry values;
- struct fields, casts, slice lengths and `bool` equality;
- library edge cases;
- callers that rely on a callee's conditional `ensures`;
- recursion and dead functions.

Rattle proved none of the 31. The tactic is strong enough for these shapes: the 11 true versions were all proved. The translation itself held up. What failed was the plumbing around it:

| Finding | Fix |
| --- | --- |
| **Two concurrent proved builds shared the cached Bazel module.** A false contract was reported as proved, and the user got the other program's executable | An exclusive file lock covers the whole write, build and copy sequence. After the build, zoni checks that the crate Bazel built is the one it wrote |
| A guarded `unwrap` of an `Option<bool>` or `Option<i32>` emitted a `0` stand-in of the wrong type, which failed the whole build | The stand-in has the payload's type. A struct payload is not translated. A build that fails for any reason other than unproved goals is retried with no contracts |
| Shifts of types other than `u32` did not compile with `rustc` or Rattle | The range check uses the amount's type (`tests/conformance/zn_shifts.zn`) |
| Functions whose contracts were not translated were missing from the report | Every function with a contract gets a line: proved, left out (and why), or not stated, because of a loop or an untranslated `requires` or `ensures` |
| The report said "did not prove N clauses" when one failed, and counted declaration-implied clauses as written | "N clause(s) left out, since Rattle could not prove all of them", with implied clauses called out |
| The interpreter's contract checking trapped with "overflow" on mathematical arithmetic past 128 bits, while Z3 and Rattle proved the clause | The trap is now "contract arithmetic beyond 128 bits (not checked)", which is undecided rather than false |

Regression tests: `tests/rattle/contracts.zn` and the `rattle_proves_contracts` test (run when `ZONI_RATTLE` and `ZONI_BAZEL` are set), plus `zn_shifts.zn` in the conformance set.

**Lesson.** The proof checkers were sound; the build orchestration was not. A claim about an artifact is only as good as the link between the report and the bytes that were checked. Locking and re-reading the checked crate close that gap for concurrent builds on one machine.

## 2026-12-21 · E17: Loop invariants to Rattle

**What changed.** Functions with loops now state their contracts to Rattle as well. Each Core loop invariant is translated into AnTT, as a proposition about the loop's state `now`, and written to the crate's `proofs/Invariants.antt`, one record per function:

```antt
abbrev pub zf_isqrt {𝓁} : zf_isqrt-given {𝓁, _}
zf_isqrt = record {
  l1 = λ now. ((pos (now.v1_lo) <ℤ pos (now.v2_hi)) × …) × ((pos (now.v1_lo) *ℤ pos (now.v1_lo)) ≤ℤ pos (now.v0_n)) × …;
}
```

The translation reuses `contracts.rs`, including definedness, with a few differences:
- Variables become fields of `now`.
- `&` slices are read as `.now`, and the current value of a `&mut` parameter as `.old`.
- The function's `requires` become a hypothesis over the entry arguments `now.args`, because Rattle proves each loop knowing only what the function knows.
- The range invariant that every `.zn` `for` loop carries (`start <= i and (i <= end or i == start)`) goes in too. It is what lets the `ensures` see that the counter reached the bound.

**Results.** Rattle now proves these contracts about the compiled code:
- `sum`, `find` and `isqrt` in `zn_loops.zn`. `isqrt` needs nonlinear facts (`lo*lo <= n < hi*hi`).
- All five loop functions of the HTTP parser in `bench/http/headers.zn`.
- `tests/rattle/loops.zn`: a bound on a running total, an invariant that needs the `requires`, an in-out parameter, and nested loops.

Two kinds of contract are left out:
- one whose invariant is false (Z3 refutes its preservation);
- one whose loop has no invariant.

`zoni diff --rattle --rattle-proved` finds no mismatches on these files.

**Soundness.** An invariant handed to Rattle is checked by Rattle, on entry and after every iteration. It cannot make a false `ensures` provable. A wrong or untranslatable invariant can only make a true contract fail to prove. Untranslatable clauses are dropped, and a loop with none is `⊤`.

**Three snags:**
1. **The numbers pass dropped invariants.** It rebuilt every `while` with `inv: vec![]`. Invariants are now kept in functions without `number`s, the same rule used for contracts.
2. **Rattle's loop state holds only variables still in use.** A `for` loop's `start` is dead after `i = start`, so an invariant that names it does not type-check. After each loop with an invariant, the generated code now reads the variables that the invariant names (`let _ = (&v3_i_start, …);`). This costs nothing after optimization.
3. **An invariant record that fails to type-check used to drop every contract.** Rattle's error names a line in `proofs/Invariants.antt`. That line is mapped back to its function, and only that contract is left out.

## 2026-12-21 · E18: The proved slowdown was code layout, not proofs

**Question.** After `#[never_panics]` (E14), the proved `.zn` HTTP parser ran at 0.94× Rust, against 0.74× unproved. Was proving costing speed?

**Measurement.** Proved binaries of `bench/http/headers.zn` from the commit before E17 (`c4580e3`) and from E17 were built in the same shared module and timed on the same machine, best of 7, 2M parses:

| Build | Time |
| --- | --- |
| Before E17, proved | 0.33–0.34 s |
| E17, proved | 0.26–0.27 s |
| E17, proved, `ensures` clauses stripped by hand | 0.26 s |
| Unproved `-O3` | 0.27 s |

The contracts make no difference, since they are proof obligations and are not compiled. The only change to the compiled source is the post-loop reads that E17 adds (`let _ = (&v, …);`). They do nothing at run time, but they change the whole-program compiler's inlining: `content_length_of` now stays its own function rather than being folded into `zn_dispatch`. The unproved build also inlines everything into `zn_dispatch` and is fast, so inlining alone is not the explanation. It comes down to how one large function is laid out. Without `perf` on this machine I could not go further.

**Conclusion.** Proving costs no speed. A proved binary is compiled whole by its verdict, and its speed swings by about 25% with small, semantically empty source changes. The benchmark now shows 0.77× proved and 0.74× unproved, and the README warns that the proved number is sensitive to layout.

## 2026-12-21 · E19: TypeScript contracts, proved about the compiled code

**Problem.** TypeScript contracts are about doubles. Number lowering retypes `f64` locals and returns to `i64` where every value is an exact integer. Until now it dropped the contract of every function it retyped, so no TypeScript contract reached Rattle.

**Restatement.** `compiler/codegen/src/restate.rs` restates a clause over the lowered types only when the restatement means the same thing. It rests on the same facts that justify the retyping: a retyped value is always an integer within ±2^53, never `-0`, `NaN` or infinite. The rules:
- Comparisons of such values agree with IEEE comparisons.
- `+`, `-` and `*` agree when an interval shows the exact result within ±2^53.
- `Math.floor` and `Math.trunc` of an integer are the integer.
- A `-0` from `-x` or `x * 0` compares like `0`, and nothing restated can tell them apart.
- A slice length converted to a double is exact, by the platform bound that lowering already assumes (lengths below 2^47).

Everything else has no restatement, including division, `f64` values that were not retyped, and wide conversions. A clause without one is left out. A contract with an unrestatable `requires` is left out entirely. Invariants are restated the same way, and an unrestatable invariant is dropped, which only weakens what Rattle is asked to prove. The report counts the left-out clauses (`Contract::unrestated`).

**Results** (`tests/rattle/ts_contracts.ts`):
- `readLength` from the proposal's first experiment: Rattle proves both clauses about the compiled code, including `result >= 0 && result <= 4294967295 && Math.floor(result) === result`.
- An off-by-one bound, refuted by Z3, is left out.
- `result * 4294967296 + 1 !== result * 4294967296` holds over the integers but not for doubles, and Z3 refutes it with `hex:00200001`. It is not restated, so it is never stated to Rattle. It is the case that a naive "doubles are integers here" translation would get wrong.
- In `ts_review2.ts`, `doWhileProved` (a TypeScript loop with an invariant) is proved by Rattle. The refuted do-while variants are not.

Functions that return a double that is not retyped (`sumTo`, with a loop-widened range) or that compare against an `f64` parameter (`indexOf`) keep their contracts on Core only. The report says so.

## 2026-12-21 · E20: Fourth adversarial review (loop invariants to Rattle)

**Setup.** A fresh agent attacked E17's claim, that "Rattle proved" for a function with loops means its Core contract holds.
- It wrote 25 false contracts, each refuted by Z3 or the interpreter. Rattle proved none of them.
- The contracts covered:
  - an invariant false only on entry, and `break`/`continue` paths that skip the update;
  - faults in the last iteration, and returns inside loops;
  - nested loops, loops in both branches of an `if`, and loops after early returns;
  - frame changes through `&mut` calls, struct fields, in-out structs, options and `unchanged`.
- Of 23 true contracts, Rattle proved 22. The other needs a fact about `to_vec`'s length.
- `zoni diff` found no mismatches.

The translation held. The findings were about completeness and the report:

| Finding | Fix |
| --- | --- |
| A function with an unreachable loop gets a Rattle loop record with no fields. The error then named the record's header line, which was blamed on the function before it, and every contract in the file was dropped | Errors in `proofs/Invariants.antt` map to the function whose `abbrev` they follow, and errors in `src/main.rt` to the function whose code they point into. That function is retried without its invariants, then without its contract. Only an error that points nowhere drops everything |
| The post-loop reads can fail Rattle's borrow check, when the invariant names a slice of a vector that the loop reassigns. That dropped every contract | Handled the same way: the function loses its invariants and reads, and only it is affected |
| After a global fallback, every left-out function was called "rejected" | Tracked per function |
| "Rattle proved" for `while true { }` reads as total correctness | The report says "for every call that returns", and TRUST.md explains partial correctness |
| Functions with an `f64` local had no report line, since their contract was cleared | Fixed by E19: such functions report how many clauses had no exact restatement, or are proved |
| TypeScript `a$` and `a_` both became `zf_a_`, and the build failed | Colliding names become `zf<index>_…`, which no other name can produce (`tests/conformance/ts_names.ts`) |
| Bazel builds every file under `src/`, `proofs/`, `specs/` and `lemmas/` in the shared module | Before each build, zoni removes every file there that it did not write |

Regression tests: `tests/rattle/recovery.zn` in `rattle_proves_contracts`, and `ts_names.ts` in the conformance set.

**Lesson.** Rattle's checking made invariants safe to hand over. The weak point was again the plumbing: mapping a failure back to its cause. One function's problem should cost one function's contract.

## 2026-12-21 · E21: Fifth adversarial review (TypeScript restatement)

**Setup.** A fresh agent attacked E19: when a TypeScript function is reported "Rattle proved", each clause should hold with its double semantics.

**Results.**
- It wrote 16 false clauses, and Rattle proved 5 of them.
- All 5 came through parameters. The restatement rules in `restate.rs` held: division, `1/-result` (detecting `-0`), `|0`, `>>>`, rounding just past 2^53, Option returns, the length bound and an off-by-one loop bound were all either left unrestated or not proved.
- Of 14 true clauses, 7 were proved.

| Finding | Fix |
| --- | --- |
| **A parameter that is only ever assigned integers was retyped to `i64`** (`if (x > 255) x = 255`, or a parameter reused as a loop counter). Its value on entry is any double, so this was a miscompile in number lowering itself, older than E19: `clamp(0.5)` was rejected by the C, `rustc` and Rattle builds, and an internal `g(0.5)` trapped. E19 then restated `x === x` as an integer tautology, so Rattle "proved" a clause that NaN refutes | Lowering counts a parameter's entry as a definition with no integer form, unless call-site specialization gives it a range (`tests/conformance/ts_param_reassign.ts`) |
| **Specialized parameters** of internal functions are integers only for the module's own calls. Restating them proved `result === Math.floor(x)` for those calls, not for every double the contract covers | `restate.rs` never restates a parameter |
| Clauses dropped by restatement were counted as "no Rattle translation". When a `requires` caused the drop, the report did not say so | Separate counts and wording: "no exact integer restatement after number lowering", and "since a `requires` has no exact integer restatement" |

Regression tests: `clampTo` and `scaled` in `tests/rattle/ts_contracts.ts` (in `rattle_proves_contracts`), and `ts_param_reassign.ts` in the conformance set.

**Also fixed.** `zoni prove` listed "proved: ensures clause 1" beside an UNPROVED well-definedness obligation for the same clause, as in `result - 1 + 2 > result` at 2^53. "Proved" there meant "true wherever defined". The line now says so: "only where the clause is defined: a well-definedness obligation for it is not proved".

**Lesson.** The restatement's reasoning was sound, but it trusted that a retyped value is an exact integer, and lowering had a hole for parameters. A translation inherits every assumption of the passes before it. Here the cross-check with Z3 on the same clauses found the hole before any user did.

## 2026-12-21 · E22: Compatibility scoreboard

**Problem.** Every subset extension so far was chosen by what the demos needed. Before widening the TypeScript subset, we wanted evidence about which constructs keep real functions out.

**Setup.** `zoni analyze` checks every function-like declaration as if it began with `"use native"`, without changing the file.
- Candidates are top-level functions, `const`-bound arrows and function expressions, and class methods.
- Each candidate goes as far through the pipeline as it can: eligible, lowered, compiled (the Core checker and number lowering), built (`--build`) and verified (`--prove`).
- The checker gained an analysis mode that keeps going after an error. It collects every blocker it can see, and only failure paths behave differently, so accept/reject is unchanged. `check`, `core` and `verify` print byte-identical output on every test and example.
- Each rejection is classified into one of 130 reasons, finer than the diagnostic codes.

The corpus is nine pinned projects (`corpus/corpus.toml`): date-fns, zod, hono, @msgpack/msgpack, the protobuf-ts runtime, fflate, uuid, jsonc-parser and noble-hashes. The numbers are in [COMPATIBILITY.md](COMPATIBILITY.md).

**Results.**
- **36 of 3138 functions (1.1%) are eligible.** All 36 lower, compile and build with clang.
  - 28 are noble-hashes bit helpers: rotates, shifts, 64-bit adds, `Chi`/`Maj` and the MD5 rounds.
  - 7 are date-fns predicates, and 1 is hono's `isWhitespace`.
- `--prove` proves all 36, but none of them has a single obligation, so the analysis records obligation counts and does not report vacuous proofs as evidence. No corpus function has a contract.
- **Blockers are mostly in signatures, not bodies.**

  | Reason | Functions blocked |
  | --- | ---: |
  | optional parameter | 775 |
  | union type other than `number \| undefined` | 673 |
  | `new` | 636 |
  | imported type | 627 |
  | generic function | 557 |
  | `string` | 512 |
  | missing return type | 498 |
  | type parameter | 468 |
  | interface type | 431 |
  | function typed by its variable (`const f: T = (x) => …`) | 426 |

  - Body constructs come next: string literals (408), closures (399), object literals (399), `this` (358), property writes (313), `throw` (267) and `?.` (258).
- **Few functions have a single blocker.** Only 272 of the 3102 blocked functions have exactly one reason, and 1033 have five or more.
- **Hidden blockers.** When a parameter's type is rejected, its uses are not checked, so whatever blocks them is never seen. A `clean` count excludes functions with such skipped uses, and it is far smaller than the optimistic count. Typing arrows by their variable alone unlocks 85 functions, but only 2 are clean.

| Clean single-blocker reason | Functions (clean, all) |
| --- | --- |
| A missing return type | 20, 20 |
| An imported name | 12, 22. date-fns unit conversions each use one imported numeric constant |
| `this` | 11, 13 |
| Element assignment `a[i] = …` | 5, 5 |
| `**` | 4, 4. Constant `2 ** 32` in noble-hashes |
| A module-level enum | 3, 3 |

**What this suggests building next**, cheapest evidence first:
1. **Return-type inference for `number`, `boolean` and `void` bodies, and `Uint8Array<ArrayBuffer>`-style type arguments.**
   - Return-type inference: 20 clean unlocks, mainly the fflate and uuid bit helpers.
   - Type arguments: 67 blocked, and they change nothing at run time.
   - Both are small changes to the frontend.
2. **Module-level and imported `const` numbers and enums, inlined.** The greedy roadmap puts module-level constants second (89 unlocked, 61 clean). Imported constants and calls are what keep the date-fns conversions out. This also needs cross-file resolution of `const` and `function` declarations.
3. **For the byte-oriented projects** (noble-hashes, fflate, uuid, msgpack, protobuf-ts): element writes (`a[i] = …`, 200 functions), `new Uint8Array(…)` (in 54 functions), the other typed arrays (`Int32Array`, `Uint32Array`: 39), and then classes with fields, since `this` is the top blocker in noble-hashes (95), msgpack (71) and protobuf-ts (43).
4. **Type resolution, strategically.** Imported types, type aliases, namespaced types and contextual typing appear in the own code of 1,484 functions, or 1,892 with interface, class, enum and global types. Many of those types may be plain `number` or `Uint8Array`, but only a type checker can say. Reading types from `tsc` (or a resolver of our own) would turn signature blockers into real answers, and would show which body constructs actually matter.
5. **Strings** (`string` 512, literals 408, templates 101) are the biggest semantic gap for hono and jsonc-parser. They are also the most expensive.

Optional parameters and object literals block many functions but unlock none on their own. They come bundled with option objects (`options?: FooOptions`), so they matter only once object types do.

**Lesson.** A ranking by "functions blocked" mostly measures how common a construct is. Fixing a common construct does not by itself make functions eligible. The useful columns are "only" (what a single feature would unlock) and "clean" (whether that is believable). The first question to ask the scoreboard was how much it could not see, and the answer was a lot.

## 2026-12-21 · E23: The first real workload: ranges, exact ratios and proved-away checks

**Setup.** The mission's first real workload was a binary-content heuristic from a private application, used read-only. It reads the first `min(len, 4096)` bytes, returns early on a NUL, counts control bytes, and finally tests `suspicious / limit > 0.12`. It is typical TypeScript: every quantity is a `number`.

Before this entry, lowering retyped nothing. Every counter stayed `f64`, the byte read went through `js_index`, and the ratio was a floating-point division. Four facts were missing:
- `Math.min` had no integer form.
- `suspicious` widened toward 2^53, so `suspicious + 1` could not be shown exact.
- The read needs `i < limit <= len`, a relation between two variables that interval analysis cannot hold.
- `js_to_number` of an option known to be `Some` was unhandled.

The public, independently written equivalent is `examples/binary/sniff.ts` (`looksBinary`, `highShare`), with the benchmark in `bench/sniff`.

**What changed in number lowering.** All of it is general machinery. Nothing names the workload or its constants.
- **A difference-bound domain.** Facts `a - b <= k` over integer-valued locals and slice lengths, kept closed incrementally:
  - Facts come from definitions (`x = y + c`, constants, `Math.min`/`max`) and branch conditions.
  - A self-increment `x = x + c` shifts them; joins keep the weaker bound; widening drops growing bounds.
  - Facts are killed on reassignment and on in-out calls.
  - Facts tighten intervals: `control <= k <= n <= 8000` bounds `control` by 8000, so `control + 1` is exact.
  - Facts prove the index in bounds (`k <= n - 1 <= len - 1`).
- **Integer `Math.min`/`Math.max`** of two exact integers. Exact integers are never NaN or -0, so JavaScript's min and max agree with integer ones. Operands are evaluated once, in order.
- **`Some` facts** for option locals bound to `Some(..)`, so `js_to_number(b)` becomes `unwrap(b) as i64`.
- **Exact quotient comparisons** (`compiler/codegen/src/ratio.rs`). For exact integers `n` and `d` with known ranges and a double `c`:
  - IEEE division rounds correctly and monotonically, so `n / d > c` holds exactly when the exact quotient lies above a threshold between `c` and the next double.
  - Over a bounded domain, any fraction between the largest quotient outside the set and the smallest inside gives the same answer.
  - We take the simplest such fraction (Stern–Brocot), as either a strict or a closed cut, whichever is simpler.
  - Results: `suspicious / limit > 0.12` with `limit <= 4096` becomes `25 * suspicious > 3 * limit`. `control / n > 0.3` becomes `10 * control > 3 * n`. `hits / n >= 0.75` becomes `4 * hits >= 3 * n`.
  - `x > 2.5` for an integer `x` is the `d = 1` case.
  - The chosen cut is checked directly before it is used.
- **`!==` refinement** trims a range that ends at the constant, which gives `n >= 1` after `if (n === 0) return`.
- **Loop non-convergence.** If the fixpoint does not converge in 64 rounds, every variable the loop assigns is forgotten. Before, the last non-converged state was used, which was unsound in principle.

**Independent evidence for the equivalence.**
- `ratio` was checked against IEEE division for every `(suspicious, limit)` pair of the original domain: 8,394,752 pairs.
- The same was done for every `(control, n)` pair of the fixture: about 32 million.
- Exhaustive and sampled tests cover other constants, all four operators, ties, negative numerators and constants, and `c = 0`.
- `zoni diff` agrees with Node across every engine, including the proved Rattle build:
  - the fixture: 447 cases;
  - the private workload (locally): 227 cases;
  - the benchmark file: 400 cases.

**From trusted analysis to checked certificate.** The C backend kept every check, so the lowered code still bounds-checked the proved read and overflow-checked `control + 1`. Removing those two checks by hand made the C build about 2× faster.

Rather than make the C backend trust the analysis:
1. Lowering now writes what it knows at each loop head into the loop's invariants (ranges, then difference constraints not implied by them).
2. `zoni prove --lowered` proves the lowered code with Z3, including those invariants. `looksBinary`: 33/33 obligations.
3. `zoni build` (C backend) omits the checks covered by trap proofs (bounds, overflow, division, shifts, conversions, unwraps) only in functions that meet all of these:
   - Z3 proves every obligation of the function, including its inferred invariants;
   - the function has no `requires`;
   - every callee contract its proof assumed belongs to another such function.

   The checks become `__builtin_unreachable()`. The call-depth check stays. `--no-trap-proofs` keeps everything.
4. Builds stop each function's proof at the first unproved obligation, with a 2 s solver timeout. `bench/sniff` builds in about 2 s.

The analysis is no longer trusted for these omissions. What is trusted is Z3, zoni's SMT encoding of Core, and the C backend, the same base as any `zoni prove` result (TRUST.md).

**Benchmark.** See `bench/sniff/README.md`.

**Open.**
- Proof budgets are wall-clock timeouts, so a heavily loaded machine could prove less and build slower code. Deterministic budgets (Z3 `rlimit`) are next.
- Exported functions with `number` parameters still get no ranges from callers. Guarded specialization is next.

**Two adversarial reviews (the sixth and seventh).**

The first attacked the number-lowering changes. It found two miscompiles and one regression. It also compared `ratio` with IEEE division on about 104 M pairs with adversarial constants (ties, ±0, subnormals, values near 2^52 + 0.5, random bit patterns) and found no disagreement.

| Finding | Fix |
| --- | --- |
| `d = Math.max(d + 1, 10)` recorded `d - d <= -1` about the new `d`, a contradiction, so the branch was treated as unreachable. 105 of 203 cases were wrong | Min/max arguments that read the assigned variable are skipped (`maxOfSelf` in `tests/conformance/ts_review6.ts`) |
| `bump(&mut x) and x > 0`: facts about the old and new `x` mixed inside one condition, and `exact_compare` turned the stale range into a wrong answer | A condition with an in-out call refines nothing. In-out targets are forgotten before any expression that writes them is evaluated, and such a write counts as a definition with no integer form (`tests/conformance/zn_inout_condition.zn`) |
| Code the analysis proves unreachable was copied unrewritten. It mentions retyped locals, so it was invalid Core (ZC0001). This predated the change, but the new facts made it about three times more frequent | Unreachable code becomes `while true { unwrap(None) }`. That is valid Core, a prover must show it unreachable, and if the analysis were wrong, the program would trap rather than compute something else (`dead1`, `dead2`, `dead3` in `ts_review6.ts`) |

The second attacked the check omission. It confirmed that each omitted check kind matches a prover obligation with the same semantics, including `MIN / -1`, `MIN % -1`, the shift width and the f64 conversion edges. Then it found a prover soundness bug, older than this work, which the omission turned into memory unsafety.

| Finding | Fix |
| --- | --- |
| An inlined callee whose body is `while true { return .. }`, called behind a guard, got a `Unit` result for the loop's impossible normal exit. Its value then read as 0 or `false`, and indexing with it produced no bounds obligation. `zoni build` omitted a reachable bounds check, and the program segfaulted | A normal exit is a result only for unit callees. Every place where the encoding met a value of an unexpected shape and silently used a default now marks the proof unsupported (`tests/soundness/inline_loop_result.zn`; `trap_proofs_omit_checks` checks that the build keeps the check and traps) |

**Also found: a Rust and Rattle backend miscompile, older than this work.** Fuzzing with `--rust` (the earlier fuzzing used only `--native`) found that a `break` in a loop's step targeted the enclosing loop. A `do … while` nested in another loop therefore left both loops. Proved Rattle builds had the same bug: Rattle proves memory safety, not that the code computes what Core says, which TRUST.md lists as tested only. The C backend had the matching flaw for a `continue` in a step, though no frontend produces one. Both backends now track whether they are in a loop's step (`tests/conformance/ts_step_break.ts`, wrong on all 4 cases before).

**Also found: loop widening clamped bounds to 2^53, which predates this work.** An inferred invariant `(s as i64) <= 2^53`, for a `u64` sum that can reach 255 times the length, exposed it. Past the last threshold, widening set the upper bound to 2^53 rather than dropping it. For f64 locals that is harmless, since a value past 2^53 has no integer form anyway. For integer locals it is a false bound: lowering then turned `s as f64` into `(s as i64) as f64`, which traps past 2^63 where the original returns a number. The bound is now dropped (`tests/conformance/zn_wide_sum.zn`). Inferred range invariants also leave out bounds at or past the platform's length limit, which Rattle does not assume. That limit had made Rattle reject `total`'s invariants.

Fuzzing after the fixes: 400 random programs from the reviewer's two generators, through Node, Core, lowered Core and C; then the 17 that had failed, through the Rust and Rattle backends as well; then 300 new programs through all six engines (Node, Core, lowered Core, C with trap proofs, `rustc`, Rattle). No mismatches and no invalid Core.

**Lesson.**
- Facts are cheap to derive and hard to scope. Two of the three lowering bugs were facts that outlived the value they described, within a single statement.
- Deleting checks raises the price of every prover bug from "a false 'proved'" to undefined behavior. The prover's silent defaults for values of the wrong shape had been harmless guesses until something acted on them.
- The prover is still not mechanically verified. What the omission rests on is listed in TRUST.md.

## 2026-12-21 · E24: First compatibility work from the scoreboard

**Setup.** E22's scoreboard suggested the cheapest unlocks: inferred return types (20 clean single-blocker functions), `Uint8Array<ArrayBuffer>` type arguments (67 blocked), and module-level constants. We implemented those and optional and default `number` parameters, one at a time, and measured the corpus after each (`corpus/analyze.sh`, numbers in [COMPATIBILITY.md](COMPATIBILITY.md)).

**What changed.**
- **Inferred return types.** A function without a return type annotation gets the type its returned values and its reachable end give: `void`, `boolean`, `number` or `number | undefined` (an element read counts as `number | undefined`, unlike in TypeScript). It is then lowered exactly as if annotated with it, so every value is checked against it on the existing path. A function whose type depends on itself through calls is rejected, as TypeScript does, and so is a combination outside the subset (`boolean | undefined`, `number` and `boolean`). Functions are inferred in dependency order, so they can call each other in any order.
- **Module-level constants.** A top-level `const X = <number or boolean literal>` is read as the literal. The read must not happen before the declaration has run, which throws a `ReferenceError`. A function declaration is hoisted and can be called before the rest of the module runs: by earlier top-level code, or through an import cycle. It may read `X` only if the module evaluates no imports and every earlier top-level statement only declares things. An arrow or function expression bound to a `const` may read constants of earlier statements. This is a static rule, not an assumption: the six corpus functions it rejects are function declarations in modules that import values.
- **`Uint8Array<ArrayBuffer>`**, `<ArrayBufferLike>` and `<SharedArrayBuffer>`: the same view as `Uint8Array`.
- **Optional and default `number` parameters.** `x?: number` is a `number | undefined` parameter. A default applies whenever the argument is `undefined`, including an explicit `undefined`, and is evaluated left to right with only the earlier parameters in scope. Native callers may leave out trailing optional arguments, which become `undefined`. Contracts on functions with a default are rejected, since a clause speaks of the arguments before the defaults apply.

**Results.**

| Step | Eligible |
| --- | ---: |
| before | 36 of 3138 (1.1%) |
| + inferred return types | 56 |
| + type arguments | 56 |
| + module-level literal constants | 57 |
| + optional and default `number` parameters | 57 (1.8%) |

- Return-type inference gave all 20 of E22's clean predictions: fflate's bit and byte readers and uuid's MD5 and SHA-1 helpers, which are now 9 and 10 eligible functions where there were none.
- Type arguments and optional parameters unlocked nothing, as E22 predicted. They do remove 67 and 775 reported blockers and uncover hidden ones: uuid's `offset ??= 0` and `offset + 16` on an optional parameter, which used to be skipped uses.
- Module-level literal constants unlocked one function, hono's `parseIPv6HexCode`. Top-level constants in this corpus are almost all objects, arrays and computed values.
- All 57 build with clang. Z3 proves 56 vacuously (no obligations). fflate's `b8` has two unproved "exact integer" obligations, since its product can pass 2^53.

**Two defects found, both older than this work.**

| Defect | Fix |
| --- | --- |
| The Core checker treated `while true { .. } step { if !c { break } }`, the translation of `do … while (c)`, as a loop that never exits: it looked for a `break` in the body only. A function ending in a `do … while` therefore had no final `return`. Annotated `number` it was accepted, and annotated `number \| undefined` it lacked its `return undefined`. The interpreter printed `undefined`, C returned garbage and Rust trapped (10 of 14 cases wrong). Inference would have inferred `number` for such a function | `block_diverges` also looks in the step (`compiler/core/src/check.rs`). `tests/reject/do_while_falls_off.ts` is now rejected (ZT0303), and `loopExit`/`loopExitTyped` in `tests/conformance/ts_infer_return.ts` agree on every engine |
| A top-level declaration named `Math`, `Number`, `NaN`, `Infinity` or `undefined` did not hide the global. With `const Math = { floor: … }`, a native `Math.floor(x)` was translated as the builtin: `f(1.5)` gave 9007199254740992 where Node gives 10 | Top-level value names hide those globals, so such uses are rejected (`tests/reject/shadowed_globals.ts`, `shadowed_nan.ts`) |

**Tests.** `tests/conformance/ts_infer_return.ts`, `ts_module_consts.ts`, `ts_type_args.ts` and `ts_optional_params.ts` (3,437 cases with the suite's seed, 0 mismatches across Node, Core, lowered Core, C, `rustc`, Rattle and proved Rattle). Fourteen new rejection tests in `tests/reject/` (and nine more after the review, below). The analysis fixtures now cover each feature. `check`, `core` and `verify` print byte-identical output, before and after, for every earlier test and example (183 comparisons). An argument of type `number | undefined` still has no command-line form, so the optional-parameter tests drive internal functions through exported ones.

**Not done, and why.**
- **Imported constants and functions** (date-fns' unit conversions, 12 clean). They need cross-file resolution. Faking it per file would not be sound.
- **Enums** (jsonc-parser's `CharacterCodes`). Node's type stripping does not run them, and a non-`const` enum is a mutable object.
- **Computed constants** (`const K = 1 << 4`, `2 ** 32`). They would need constant folding with exact JavaScript semantics.
- **Narrowing parameters.** `x !== undefined` narrows only `const` bindings, so an optional parameter is usable only through `??`, `=== undefined` and passing it on. Narrowing parameters that are never assigned would be the next small step. `??=` is also unsupported.
- **`boolean` optional and default parameters.** They need a `boolean | undefined` type.

**Lesson.** The scoreboard's `clean` column predicted the unlocks exactly (20 and 1). `only` without `clean` predicted nothing: the features with large `blocks` counts mostly uncovered the next blocker. Both defects were found by asking, of each new feature, what the code it relies on assumes: inference relies on the fall-off check, and module constants on name resolution at the top level.

**Adversarial review (the eighth).** An independent review of this branch found two defects in the new features, both translations of code that throws in JavaScript into code that returns a value, and four older ones.

| Finding | Fix |
| --- | --- |
| `const Y = f(1), X = 3`: `f` reads `X` before it is initialized (a `ReferenceError` when the module loads), but only earlier *statements* were checked, so `x + X` became `x + 3`. Also through `export const` | Each declarator counts: a constant is initialized first only if no earlier declarator of its statement runs code. A destructuring declarator never counts as running nothing, since its defaults run code (`const { a = f(1) } = 0 as {}`) (`tests/reject/module_const_declarator.ts`, `_export.ts`, `module_const_pattern_default.ts`) |
| `function f(y = Math.abs(-2), Math = 1)`: the parameter `Math` is in its TDZ while `y`'s default runs, which throws. The checks for `Math.f(..)` and `Number.CONST` looked only at bound names, not at names in their TDZ, so the builtin was used. The local form, `const a = Math.abs(x); const Math = 5`, predates this work | One test, `is_global`, covers locals, parameters, names in their TDZ, rejected names and top-level declarations, for `Math`, `Number`, `NaN`, `Infinity` and `undefined` (`default_param_global_tdz*.ts`, `local_global_tdz*.ts`) |
| (older) A parameter or local named like a native function did not hide it: `g(g)` with a parameter `g` called the native `g`, where JavaScript throws a `TypeError` | Calls check local scopes first (`call_shadowed_function.ts`) |
| (older) `let a` in a function body that redeclares the parameter `a`, a `SyntaxError`, was accepted | Rejected with ZT0001 (`param_redeclared.ts`) |
| (older) `zoni diff` panicked ("unbound local") on a `@case` line with fewer arguments than parameters | Every case is checked first: an exported function, the right number of arguments, each of a type the command line can pass (`tests/diff/case_arity.ts`, `optional_case.ts`, test `diff_checks_cases`) |
| An exported function with an optional or default parameter was reported `native` by `zoni check`. `zoni build` then left it out silently, and `zoni diff` aborted the whole file | `zoni check` warns (ZT0106, new), and `zoni diff` skips it as it does functions with struct parameters (`tests/conformance/ts_optional_entry.ts`) |

The corpus scoreboard is byte-identical after these fixes, and so is the output of `check`, `core` and `verify` on every earlier test and example.

**Lesson.** Both new defects were the TDZ again, at a finer grain than the rule had been written for: declarators within a statement, and parameters within a parameter list. A rule about "before" has to name the unit of evaluation it orders.

**Re-review.** The fixes above passed an independent re-review. It listed four more older defects, fixed in a follow-up.

**Follow-up: early errors and `zoni diff` cases.**

| Finding | Fix |
| --- | --- |
| (older) Duplicate parameters, `f(x: number, x: number)` and `f(x: number, x = 1)`, a `SyntaxError` in a module, were accepted. The second `x` won | Rejected with ZT0001 (`tests/reject/early_dup_param.ts`, `early_dup_default_param.ts`) |
| (older) Other early errors were accepted and compiled to code that returns a value where JavaScript refuses to load the module: `let y = 1; let y = 2` in one block or `for` head; a parameter or `const` named `eval` or `arguments`; parameters named `yield`, `static`, `implements`, `let` or `package`; `function g() {}` and then `var g = 3` at the top level | ZT0001 for each, with the note that JavaScript rejects the whole module. A top-level early error rejects the file, as a syntax error does, in `check` and in `analyze` (`early_dup_let.ts`, `early_dup_for_head.ts`, `early_eval_param.ts`, `early_arguments_const.ts`, `early_reserved_params.ts` with one error for each of its five functions, `early_top_level_var.ts`, `early_import_dup.ts`, `early_reserved_top_level.ts`). Valid near misses are accepted and agree on every engine: shadowing a parameter in an inner block or a loop body, overloads, a parameter named like a function, `var` declared twice (`tests/conformance/ts_early_ok.ts`) |
| (older) `zoni diff` read standard input while checking a `// @case f -` line, and would read a file for `@file`, before running anything | Cases are checked without reading anything. `-` is rejected, since each engine would need the same input; `@file` is read only when the case runs (`tests/diff/case_stdin.ts`) |
| ZT0106 (no entry point) was also reported for functions that were rejected anyway | Reported only for accepted functions (`tests/diff/optional_rejected.ts`) |

The preferred fix was oxc's semantic checker (`oxc_semantic`), which reports all of ECMAScript's early errors. It is not in the offline cargo registry, and fetching it is outside this work's network rule. The checks are therefore targeted: the top level of every file, and the parameters, blocks and `for` heads of native functions, the only code Zoni compiles. Other early errors are reported only where the parser reports them. To check that nothing Node accepts is rejected, every repro and new rejection test was run in Node, which throws a `SyntaxError` on each. The output of `check`, `core` and `verify` is byte-identical to the base binary for all 183 earlier tests, examples, benchmarks and `.zn` files. The corpus scoreboard is byte-identical, and with `--include-tests` (2206 files) no file has an early error, before or after.

**Review of the follow-up.** An independent review found that the early-error checks assumed every file is a strict ES module.

| Finding | Fix |
| --- | --- |
| (regression) Node runs a `.cts` file, and a `.ts` file without module syntax, as CommonJS: sloppy mode code whose top level is a function body. There `function f(x: number, x: number)`, `var yield = 3`, two `function h` and, even under `"use strict"`, `function h() {}` with `var h = 2` are valid; the follow-up rejected them with ZT0001 | The module kind is decided as Node 26 does (extension, then the nearest `package.json` `"type"`, then syntax detection; TYPESCRIPT_SUBSET.md, "Early errors"). Strict-mode rules apply to strict mode code only (an ES module, a `"use strict"` file or function, a class body), and the lexical function declaration rules to ES modules only. Accepted CommonJS files agree with Node; their ES module versions and strict CommonJS versions are still rejected (`tests/commonjs/`, run by `module_kinds_follow_node`) |
| A legal `var` repeated in a native function (`var a = 1; var a = 2`, `for (var i = 0, i = 1; ;)`, `var x` over a parameter) was reported as ZT0001 | ZT0101 (`var` is unsupported) as before, and no ZT0001 (`tests/reject/var_redeclared.ts`, with the new `// expect-not:` line of the rejection harness) |
| A top-level `let`/`const` clashing with a `var` in a block or loop head (`let a = 1` and `{ var a = 2 }`) was accepted | Every `var` outside nested functions counts (`tests/reject/early_top_level_block_var.ts`, `tests/commonjs/block_var_let.ts`) |

Each behavior was checked in Node 26.8 before it was written down, which also showed two rules that are not in the specification. Node's type stripping parses a file with any `import` or `export` statement, type-only ones included, as a module, and rejects a reserved word or `await` as a binding there although the stripped file runs as CommonJS; repeated parameters stay valid in such a file. And it rejects a top-level `return` even in `.cts`, so CommonJS is parsed as a script. Zoni follows both. Syntax detection needs two parses for a CommonJS file. For the 111 earlier test, example and benchmark files, the output of `check`, `core` and `verify` is byte-identical to the previous binary's, except one message, which now says that `arguments` cannot be declared "in a module" (it said "in strict mode code"). The corpus scoreboard is byte-identical (57 of 3138), also with `--include-tests`, where no file has an early error.

**Review of the module kinds.** A second review found six places where Zoni and Node 26.8 disagreed about a file, each checked in Node before it was fixed. Zoni accepted: a class named with a strict-mode reserved word in sloppy CommonJS (`class yield {}`; a class, its name included, is always strict mode code, so every class name is now checked, nested ones and class expressions included); a `"use strict"` after statements that type stripping erases (`type`, `interface`, `declare`, `import type`, `export type`, overload signatures, namespaces of types), which oxc leaves out of the directive prologue but Node sees first (the prologue is now read past erased statements, in files and function bodies; an escaped or parenthesized string still ends it); `var yield` after `import type fs = require("fs")`, which type stripping parses as a module although the file stays CommonJS (it now sets the module goal, not the kind); a symbolic link, judged by its own path where Node uses the real path (extension and `package.json` alike); and a `package.json` Node refuses ("Invalid package config": empty, not UTF-8, not a JSON object, or a non-string `"type"` or `"name"`, duplicates included), where Zoni fell back to syntax detection (it is now rejected with `ZT0001`; one byte order mark is skipped, as Node does). Zoni rejected `export namespace N { export type T = number }`, which is erased entirely and so does not make the file an ES module. `module_kinds_follow_node` now checks Node's error text and Zoni's message for each rejected file (`// node:`, `// message:`), says when it skips Node, and runs a copy of `tests/commonjs` in a temporary directory with its own root `package.json`, adding the package-config and symbolic-link cases there. The output of `check`, `core` and `verify` on the 113 earlier test, example and benchmark files, and the corpus scoreboard (also with `--include-tests`), are byte-identical to the previous binary's. Node's JSON reader does not check values it skips, so Zoni, which parses the whole file, still rejects a few malformed `package.json` files that Node accepts (`{"a": [1,,2]}`). A third review found more disagreements, each again checked in Node 26.8 before it was fixed, and each now a file in `tests/commonjs` (or a generated case in `module_kinds_follow_node`). The strict mode directive: `"use strict" as any`, `"use strict" satisfies string`, `"use strict"!` and `<T>"use strict"` leave only the string once types are stripped, so they are directives to V8 (`has_use_strict` now looks through those, not through parentheses, in files and function bodies, after erased statements too; `strict_as_any.ts`, `strict_satisfies.ts`, `function_strict_non_null.ts`, `strict_wrapped_not_a_directive.ts`); and type stripping (swc) treats code as strict when its first statement starts with the `"use strict"` token, even `"use strict" + 1`, and then checks the names it parses, also those it erases (`swc_strict_first_token.ts`, `swc_strict_dup_params.ts`). Names in TypeScript-only declarations are checked by swc in strict or module code: `declare const eval`, `declare function yield()`, an overload `function eval(): void`, a parameter of a function type, `import { type x as eval }`, `import type eval = require(..)`, `import type await from ".."` (`reserved_*.ts`), while type aliases, interfaces, type parameters, enums, `declare namespace yield {}` and a type-only specifier without `as` are not (`type_only_names.ts`). These checks, and the others below, now run in one walk over the whole program (`compiler/typescript/src/early.rs`), not only the top level: it tracks, for each function and class, whether V8 sees strict code that is kept, whether swc sees strict code, and whether the code is a type, an ambient declaration or a native function (whose names the lowering checks itself), so nested functions and class bodies are checked too (`nested_reserved.ts`, `nested_dup_params.ts`). New checks: a legacy octal literal (`010`, everywhere: swc refuses it even in sloppy code) or octal escape, `"\8"` and `"\9"`, `delete x`, an HTML-like comment in a file type stripping parses as a module, `eval` and `arguments` assigned or used as a label, reserved words used as labels and references, and `with` (everywhere) (`legacy_octal.ts`, `import_type_octal_escape.ts`, `strict_eight_escape.ts`, `strict_delete.ts`, `import_type_html_comment.ts`, `import_type_eval_assign.ts`, `strict_label.ts`, `strict_reference.ts`, `with_statement.ts`, `sloppy_legacy.ts` for what sloppy code may still do). A class expression named `await` is refused in sloppy CommonJS too, the declaration `class await {}` is not (`class_await_expression.ts`). `module N {}`, `declare module M {}` and `export module N {}` are refused, as Node refuses them (`ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX`), and `declare module "m" {}` is not (`module_keyword*.ts`, `declare_module_string.ts`). An ES module may not export a name twice, have two `export default`s or export a name it does not declare as a value (`export { T }` of a type alias or of a type-only import) (`export_*.ts`); CommonJS has no such checks, `module.exports` being an object. A byte order mark followed by a hashbang is accepted (generated `bom_hashbang*.ts`). The rest of type stripping's refusals are modeled too: an enum, a namespace with values, `import x = ..` that is not `import type`, `export =`, a parameter property, `<T>x`, and decorators and `accessor` fields, which strip-only mode keeps and V8 cannot run (`strip_*.ts`); like `export { T }` of a type, these are refused by `check` and the commands that compile but not by `analyze`, which scores TypeScript a compiler would translate, so the scoreboard does not change. A file Node does not strip types from (`.tsx`, `.TS`, `.MTS`, `.js` and any extension other than `.ts`, `.mts`, `.cts`) is refused by `check` and the compiling commands, with the reason (`unstripped_extensions_are_refused`). The package config reader is now a model of Node's (`compiler/typescript/src/package.rs`, which says how): it compares keys as written (`{"typ\u0065": "module"}` has no type) but unescapes values, ignores what follows the object as long as the last token is `}`, skips other values by counting brackets without checking them (so the `{"a": [1,,2]}` above is now accepted, as Node does), and, when Node's ES module loader looks a `.ts` file up (to import it, or because it is an ES module), parses `"exports"` and `"imports"` with `JSON.parse`; `module_kinds_follow_node` generates a case for each, and now requires a rejected file to fail both when Node runs it and when the runner imports it (the two errors can differ: Node retries an ambiguous file that fails as CommonJS as an ES module and reports that error when it is imported; one package case, `"exports"` that is not JSON, fails only when imported). The differences that remain are listed in TYPESCRIPT_SUBSET.md, "Early errors": redeclarations in blocks of non-native functions, a catch parameter redeclared in its block, simdjson's limits, `require` of a file in a package whose `"exports"` is not JSON, and the strict mode and swc-only errors not listed there. A battery of 170 small programs, each run by Node and checked by Zoni in eight settings (sloppy, after a type-only import, after an erased statement and `"use strict"`, after `"use strict" + 1`, as `.mts` with and without an export, after `export {}` in a `.ts` file, and as `.cts`; 1,360 files), and about 70 package configs, found no other disagreement. The output of `check` and `core` on the 109 earlier test, example and benchmark files, and the corpus scoreboard (also with `--include-tests`), are byte-identical to the previous binary's; `verify` differs only where the solver's time limit makes it differ between two runs of the same binary (`examples/http/headers.ts` gives five or six warnings with either). An independent review of that commit (ce34229) found five more, all checked in Node 26.8 and fixed with a file each in `tests/commonjs`. Abstract members were not treated as erased, so Zoni refused `abstract accessor x: number`, `protected abstract accessor z` and decorated abstract members, which Node erases whole (`abstract_members_erased.ts`); the same file covers the TypeScript grammar errors oxc's parser reports and swc does not, now dropped: a decorator on an overload, an abstract method or a constructor overload, `static abstract`, `private abstract` and `abstract async` (swc refuses `abstract private` and `async abstract`, `abstract_private_order.ts`), and generator overloads. While checking these, an abstract property or method in a class that is not abstract turned out to be refused by swc and accepted by Zoni (`abstract_member_outside_abstract_class.ts`). The extension check used a symbolic link's own name while the module kind used the real path; both use the real path now, and `module_kinds_follow_node` adds a `.js` link to a `.ts` file (stripped) and a `.ts` link to a `.js` file (not). A reserved word as an index signature's parameter (`{ [yield: string]: number }`) is refused in swc's strict mode code (`index_signature_reserved.ts`). Probing `await` further showed that swc reserves it only from a file's first `import` or `export` statement on, and not in `declare` declarations, where Zoni had reserved it in the whole file (`await_before_import.ts`, `await_after_import.ts`, `strict_before_import.ts`: strict mode errors do apply before that statement); and that swc parses `await` followed by an operator, `(`, `[` or `.` in a function that is not `async` as an `await` expression, even in sloppy code (`await_expression_in_function.ts`). The remaining known gaps are now listed one by one in TYPESCRIPT_SUBSET.md, "Early errors" (`export as namespace`, `arguments` in a class field or static block, duplicate `__proto__`, `if (x) function g() {}`, a labelled function in swc's strict mode code, a `for (var i = 0 in o)` initializer there, and block redeclarations outside native functions). The battery (now 203 programs in eight settings, 1,624 files) and the review's repros agree with Node, apart from three repros that fail only at run time; the corpus scoreboard is unchanged. A review of 7ef2a3e found that swc checks an index signature's parameter only where it reads strict mode code by a `"use strict"` or a class, or after the first `import` or `export` statement, not in all of a file with one, so Zoni refused `type T = { [yield: string]: number }` before an `import type` (`index_signature_before_import.ts`); and that dropping oxc's `static abstract` error everywhere accepted `static abstract constructor()`, which swc refuses (`static_abstract_constructor.ts`). An abstract method with a private name (`static abstract #m(): void`, `abstract #m(): void`, also in a class that is not abstract) runs in Node, so oxc's error for it is dropped too, while an abstract field or `accessor` field with a private name stays refused (`abstract_private_field.ts`). `(await => 1)` in a function, `await + 1` in a static block and `static constructor() {}` are added to the gaps listed in TYPESCRIPT_SUBSET.md. The battery (217 programs, 1,736 files) and both reviews' repros agree with Node, apart from the same three run-time failures, and the corpus scoreboard and the `check` and `core` output are unchanged.

**Open.** Replacing the targeted checks with `oxc_semantic` remains worthwhile once it can be vendored. Non-native code is now walked throughout, but only for the errors listed in TYPESCRIPT_SUBSET.md; redeclarations are still checked only at the top level and in native functions. Type stripping's refusals are modeled for `check` and compiling, not for `analyze`.
