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
- Proof budgets were wall-clock timeouts, so a heavily loaded machine could prove less and build slower code. **Resolved:** build-time proofs now use Z3's per-query resource limit (`rlimit`, 2,000,000 per obligation), with a 30 s timeout as a backstop only. A budget ten times smaller proves the same functions in every example and conformance file tried. Two builds give byte-identical executables.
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

## 2026-12-21 · E24: Specification challenge

**Problem.** A proof shows that the code meets its contract. It does not show that the contract says enough. `readLength`'s contract from E1 only required an integer in `[0, 2^32)` for long inputs, and a `readLength` that always returns `0` proved just as well.

**Built.** `zoni challenge FILE` (`cli/src/challenge.rs`, `cli/src/mutate.rs`). It is a subcommand rather than a `zoni verify` flag: it runs the prover once per mutant and takes minutes on the HTTP parser, and its exit status means "a mutant survived", not "verification failed". For each function with a contract, `panics never`, an allocation budget or declared effects, it plants mistakes in the Core body (mutants) and re-runs the original's obligations on each one.
- Families: constant returns (one `return` gives `0`, `1`, `-1`, `true`/`false`, `None`, `Some(c)`, `Ok(())`, an `Err` variant or a parameter), always (every `return` gives the same constant), byte order (literal indices into the same slice swapped or reversed), off-by-one literals and comparisons, ignored parameters (a use reads a constant or another parameter of the same type), missing mutations (an assignment dropped), arithmetic (`+`/`-`, `*`/`+`, shifts and bitwise operators exchanged), swapped operands, conditions (negated, `&&`/`||` or `==`/`!=` exchanged), unexpected allocations (a `to_vec` of a slice parameter on entry or in a loop, when there is an allocation budget or declared effects without allocation), and loop termination (the condition negated, `false` or off by one, or the step dropped).
- At most 100 mutants per function (`--max-mutants`), picked round-robin over the families, in body order within each. Syntactic duplicates and ill-typed mutants are dropped. Runs are deterministic for a given seed; a Z3 timeout under heavy machine load can still turn a "killed (unknown)" into a survivor.
- A mutant is **killed** when an obligation of the original is refuted, unproved or unknown, or when `zoni verify` rejects its budget or effects. Obligations that the original itself does not prove are tolerated, so a function with one unknown overflow check still gets challenged. The prover stops at the first failed obligation (`Options::early_exit`). A function whose original is refuted, vacuous, unsupported or over its budget is skipped.
- A mutant that survives is run against the original in the interpreter, on the file's `// @case` inputs and about 400 generated ones (the `zoni diff` generators, with byte strings sampled from the `// @case` inputs, the function's own literals, and index arguments related to the byte lengths). Inputs that break a `requires` are dropped. A survivor that differs is reported with the input and both results: a concrete gap in the specification. One that differs only by not finishing (fuel or stack exhausted) is marked `*`: contracts are partial correctness, so no proof can kill it. One that no input tells apart is **possibly equivalent**.
- `--json` gives the same report as data.

```
$ zoni challenge tests/challenge/weak_read_length.ts
readLength  tests/challenge/weak_read_length.ts:7:8
  original: 6/6 obligations proved
  44 mutants (45 candidates, 1 duplicate, 0 ill-typed): 26 killed by proof, 18 survived, 0 possibly equivalent; 358 cases
  killed: 25 refuted, 1 unproved
  SURVIVED    [constant-return] `return bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] ...` returns Some(0)  tests/challenge/weak_read_length.ts:12:3
              differs on (bytes = hex:313233343536): original returns 825373492, mutant returns 0
  …
  SURVIVED    [byte-order] reverse the order of the indices 0..=3 into `bytes`  tests/challenge/weak_read_length.ts:12:16
              differs on (bytes = hex:313233343536): original returns 825373492, mutant returns 875770417
  …
```

**Contracts strengthened by hand.** Each new clause states the intended behavior, from the function's documentation, not from its code. Nothing was weakened.
- `readLength` (`examples/packet/packet.ts`): the result is `bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3]`. The old contract is kept as `tests/challenge/weak_read_length.ts`.
- `transfer` and `outcome` (`examples/ledger/transfer.zn`): which error each failure returns, and `outcome`'s code for each case. This needed `result.unwrap_err()` in an `ensures`, which the `.zn` frontend now accepts.
- `bench/http/headers.zn`: every function. `next_line` lands just after a CRLF, at or after `from + 2`, and returns `None` near the end; `field_matches` only accepts a name followed by a colon, with matching first and last bytes; `value_start` lands after a colon and blanks; `value_end` stops at CR; `parse_uint` reads decimal digits (the last digit, and exact one- and two-digit values); `content_length_of` stays below 2^53 and finds nothing in a buffer too short for the name. Loop invariants carry these facts.
- TypeScript `fieldMatches`, `parseUint` (in `examples/http/headers.ts`, `examples/http/tasks/case-insensitive.ts` and `bench/http/bench.ts`) and `lower`: the colon after the name, `undefined` for an empty range, and ASCII lowercasing (with `NaN` in, `NaN` out).
- `tests/conformance/zn_loops.zn` (`fnv1a`, `sum`, `find`, `clamp_add`), and `total`, `bumped`, `ob`, `oi` in the Rattle fixtures.

**Results.** Before is `main` at f5aa39e, after is this change. Both columns come from the same `zoni challenge` build (default options, seed 1). Survivors marked `*` differ only by not terminating. "Killed" and "survived" add up to the mutant count with the possibly equivalent ones.

| File | Function | Mutants | Killed | Survived | Possibly equivalent |
| --- | --- | --- | --- | --- | --- |
| `examples/packet/packet.ts` | `readLength` | 44 | 26 → 44 | 18 → 0 | 0 |
| `examples/ledger/transfer.zn` | `transfer` | 58 | 52 → 58 | 6 → 0 | 0 |
|  | `outcome` | 25 | 7 → 23 | 16 → 0 | 2 |
| `examples/ledger/mistakes/allocating-helper.zn` | `outcome` | 25 | 7 | 16 | 2 |
| `examples/ledger/mistakes/omitted-credit.zn` | `outcome` | 25 | 7 | 16 | 2 |
| `examples/ledger/mistakes/rejects-all.zn` | `outcome` | 25 | 7 | 4 | 14 |
| `bench/http/headers.zn` | `next_line` | 58 | 24 → 52 | 12 (3*) → 3 (3*) | 22 → 3 |
|  | `field_matches` | 61 | 34 → 59 | 22 (2*) → 2 (2*) | 5 → 0 |
|  | `value_start` | 73 | 33 → 67 | 3 (1*) → 4 (4*) | 37 → 2 |
|  | `value_end` | 26 | 14 → 23 | 12 (3*) → 3 (3*) | 0 |
|  | `parse_uint` | 89 | 28 → 84 | 48 → 0 | 13 → 5 |
|  | `content_length_of` | 14 | 5 → 8 | 4 → 6 | 5 → 0 |
|  | `bench` | 49 | 26 → 34 | 6 (2*) → 1 | 17 → 14 |
| `examples/http/headers.ts` | `nextLine` | 53 | 4 | 43 (6*) | 6 |
|  | `fieldMatches` | 65 | 7 → 26 | 44 (3*) → 25 (3*) | 14 |
|  | `valueStart` | 84 | 15 → 9 | 48 (4*) → 54 (6*) | 21 |
|  | `valueEnd` | 27 | 2 | 25 (7*) | 0 |
|  | `parseUint` | 100 | 8 → 33 | 80 (3*) → 55 (3*) | 12 |
|  | `contentLengthOf` | 23 | 3 | 17 | 3 |
| `examples/http/tasks/case-insensitive.ts` | `nextLine` | 53 | 4 | 43 (6*) | 6 |
|  | `lower` | 32 | 0 → 32 | 32 → 0 | 0 |
|  | `fieldMatches` | 69 | 7 → 26 | 23 (3*) → 8 (3*) | 39 → 35 |
|  | `valueStart` | 84 | 15 → 9 | 48 (4*) → 54 (6*) | 21 |
|  | `valueEnd` | 27 | 2 | 25 (7*) | 0 |
|  | `parseUint` | 100 | 8 → 33 | 79 (3*) → 54 (3*) | 13 |
|  | `contentLengthOf` | 23 | 3 | 17 | 3 |
| `examples/http/tasks/case-insensitive-attempt.ts` | `nextLine` | 53 | 4 | 43 (6*) | 6 |
|  | `valueEnd` | 27 | 2 | 25 (7*) | 0 |
|  | `parseUint` | 100 | 8 | 79 (3*) | 13 |
| `bench/http/bench.ts` | `nextLine` | 53 | 4 | 43 (6*) | 6 |
|  | `fieldMatches` | 65 | 7 → 26 | 49 (3*) → 30 (3*) | 9 |
|  | `valueStart` | 84 | 15 → 9 | 11 (1*) → 16 (5*) | 58 → 59 |
|  | `valueEnd` | 27 | 2 | 25 (7*) | 0 |
|  | `parseUint` | 100 | 8 → 33 | 75 → 52 | 17 → 15 |
|  | `contentLengthOf` | 23 | 3 | 6 | 14 |
|  | `bench` | 45 | 7 → 5 | 14 (6*) | 24 → 26 |
| `tests/conformance/zn_loops.zn` | `fnv1a` | 23 | 9 → 17 | 14 (2*) → 6 | 0 |
|  | `sum` | 19 | 14 → 19 | 5 → 0 | 0 |
|  | `find` | 29 | 13 → 26 | 16 (3*) → 3 (3*) | 0 |
|  | `isqrt` | 35 | 27 | 8 (8*) | 0 |
|  | `clamp_add` | 71 | 48 → 69 | 21 → 0 | 2 |
| `tests/rattle/loops.zn` | `total` | 19 | 14 → 19 | 5 → 0 | 0 |
|  | `count_to` | 19 | 15 | 3 (3*) | 1 |
|  | `bump_by` | 27 | 27 | 0 | 0 |
|  | `bumped` | 6 | 0 → 6 | 6 → 0 | 0 |
|  | `grid` | 40 | 40 | 0 | 0 |
|  | `no_invariant` | 19 | 4 | 14 (3*) | 1 |
| `tests/rattle/contracts.zn` | `ob` | 3 | 3 | 0 | 0 |
|  | `oi` | 6 | 4 → 6 | 2 → 0 | 0 |
| `tests/rattle/recovery.zn` | `first` | 19 | 15 | 3 (3*) | 1 |
|  | `dead` | 25 | 6 | 0 | 19 |
|  | `vb` | 22 | 17 | 3 (3*) | 2 |
|  | `plain` | 2 | 2 | 0 | 0 |
| `tests/rattle/ts_contracts.ts` | `readLength` | 44 | 26 | 18 | 0 |
|  | `readLengthRounding` | 44 | 1 | 43 | 0 |

Over all 55 challenged functions: 2,361 mutants; killed 693 → 1,100; survived 1,238 → 909 (121 → 128 only by not terminating); possibly equivalent 430 → 352. Eleven functions are skipped in both runs because the original is refuted or over budget: the planted mistakes (`readLengthSigned`, the ledger mistakes' `transfer`, `case-insensitive-attempt.ts`'s `valueStart` and `contentLengthOf`, and the refuted Rattle fixtures).

**What is left, and why.**
- **Contracts without quantifiers cannot say "first" or "every".** `find` can say the byte at the result matches and the first and previous bytes do not, but not that no earlier byte matches. `field_matches` can name the first and last bytes, not every byte. `content_length_of` can bound its result but cannot say which header it parsed (6 survivors). `value_start` states completeness only for a one-byte name on the first header line.
- **Hashes and sums.** `fnv1a`'s contract states only the empty-input value. Z3 gave up on the one-byte instance (`xor` and `wrapping_mul` in a loop), so 6 survivors remain.
- **TypeScript loops.** `nextLine`, `valueEnd` and `valueStart` in the three TypeScript copies have budgets but no contract. Clauses about their results need loop invariants over `number` indices, and Z3's floating-point theory timed out on every one tried, even with a 60 s timeout. Those functions stay weak, and the `.zn` port of the same parser carries the strong contracts.
- **Callers of a newly specified callee prove less.** Once `fieldMatches` has a contract, `valueStart` assumes it instead of inlining the body. In the TypeScript copies this cost 6 kills in `valueStart` (15 → 9), 2 in `bench`, and Z3 exactness obligations that were proved by inlining and are now unknown: two in `valueStart` (`line + name.length`), and `bench` proves 1 of 15 instead of 4 of 24. Those obligations are preconditions of the encoding, not claims: `zoni verify` reports the same claims for `valueStart` as before, from interval analysis.
- **Non-termination.** Mutants that drop a loop step or loop forever survive any partial-correctness contract (marked `*`). Ruling them out needs termination measures, which Zoni does not have.
- **Planted mistakes are left as they are.** `examples/ledger/mistakes/*.zn`, `case-insensitive-attempt.ts` and `tests/rattle/ts_contracts.ts` keep their contracts, since tests and READMEs quote them. `readLength` in `ts_contracts.ts` still has 18 survivors, the same as the weak fixture.
- **Rattle.** The new clauses about byte contents, `%` and division have no Rattle translation. They are proved on Core by Z3 only, and the build report counts them (for example, `total`: 2 proved, 3 untranslated). `next_line`'s `>= from + 2` was split from its byte clause so that Rattle keeps proving the arithmetic part. In the proved builds rerun for this entry (`packet.ts`, `transfer.zn`, `bench/http/headers.zn`, `zn_loops.zn` and the Rattle fixtures), every function that Rattle proved before is still proved, with more clauses where they translate (`transfer` 9, `outcome` 4, `parse_uint` 2). `readLength`'s new clause has no exact integer restatement after number lowering (E19), so Rattle proves the same 2 clauses as before and the report counts the third.

**Regression tests.** `challenge_finds_weak_specifications` in `cli/tests/conformance.rs` runs the challenge twice on the weak `readLength` fixture. It checks that the constant-zero survivor is reported with a differing input, that a byte-order survivor is found, and that the two runs agree. On `examples/packet/packet.ts` it checks that every mutant is killed, none is possibly equivalent, and the main families are represented.

**Lesson.** The challenge found weak contracts in most examples, including those that had already been through five adversarial reviews. The reviews asked whether a proof could be wrong. This asks whether a correct proof says anything. A survivor with a concrete input reads like a counterexample and is as easy to act on. "Possibly equivalent" is often a weak input generator, not an equivalent mutant: sampling bytes from the file's `// @case` lines turned many of the HTTP parser's from equivalent to killed or concrete.

## 2026-12-21 · E25: First compatibility work from the scoreboard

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

## 2026-12-21 · E26: Guarded entries for exported functions

**Problem.** Number lowering specializes a function's `number` parameters only when every call inside the module passes an integer (E9, E23). An exported function can be called with anything, so its parameters stayed `f64`, together with every local derived from them. In `bench/sniff`, the loop counter `i < iterations` stayed a double, and so did everything compared with it.

**Built.** Each exported function with `f64` value parameters gets an integer copy, `name.guarded`. The entry first tests each `f64` argument:
- it equals its own truncation;
- it lies within ±(2^47 − 1);
- it is not −0 (`x != 0 || 1 / x > 0`).

If every argument passes, the entry returns the copy's result. Otherwise the original body runs, unchanged.

The copy's parameters get fixed specialization facts (an integer in ±(2^47 − 1)). Lowering then treats it like an internal function whose callers all pass integers. A parameter the copy's body reassigns with a non-integer is rejected and stays `f64`. If no parameter of a copy ends up specialized, or the copy's lowered code is identical to the original's, the guard is dropped and the module is lowered again without it, since it would only cost a test.

Functions with a contract (`requires` or `ensures`) get no guard. A prover of the compiled code (Rattle) would have to follow the guard's floating-point test to the copy's `requires`, which it cannot. The entry's Rattle-proved contract (`doWhileProved` in `tests/soundness/ts_review2.ts`) would then be lost, and only the copy's would be proved.

On the inputs the guard lets through, the integer copy computes exactly what the double code would. That is the same argument internal specialization already relies on. Every other input runs the original code. Nothing about which values reach which code depends on a heuristic.

**Proofs.** Each copy carries the range its guard establishes as a `requires`, added after lowering and stated over the copy's lowered types. It is a fact about the copy, not a restatement of the source contract, which covers every double. Z3 checks it at the copy's only call, in the entry. A proof of the copy therefore covers exactly the calls the guard lets through. `zoni build`'s check omission now accepts a non-exported function with a `requires` when every function that calls it qualifies too. Each such caller proved the `requires` at its calls, and the executable dispatches only exported functions. Exported functions still qualify only without a `requires`.

Three prover encodings changed so Z3 can follow the guard. Each is exact, and each has a unit test against the interpreter or against plain integer comparisons:
- `x as T` from `f64` is defined when `x` is integral and `lo <= x < hi + 1`. This is stated in floating point alone; `lo` and `hi + 1` are zero or powers of two, so they are exact. Before, it went through `fp.to_real`, and Z3 gave up on the guard's conversion even with a 120 s timeout.
- The converted value is `sbv_to_int (fp.to_sbv RTZ x)` (or the unsigned form), not `to_int (fp.to_real x)`. A bound on the result that timed out after 60 s now takes 0.1 s.
- `1 / x > 0` is `x` positive and not infinite, without the division. Proving `highShare` went from 23 s to 1.4 s.

Builds now give Z3 a resource budget of 10,000,000 per obligation, up from 2,000,000. The `requires` check at the entry's call needs between 2 and 5 million. Builds are slower: `bench/http` takes about 11 s instead of 3 s, because each function that cannot be proved spends its whole budget on its first failing obligation.

**Results.** `zoni core --lower bench/sniff/bench.ts` shows `bench.guarded` with `i64` counters. In `examples/binary/sniff.ts`, `highShare` and `highShare.guarded` are both proved trap-free, and their checks are omitted.

**Independent adversarial review (the eighth).** No wrong result, no −0/NaN/±Infinity or rounding error, and no unsound trap-freedom claim. About 3,500 adversarial cases agreed across Node, Core, lowered Core, C, `rustc` and Rattle. It confirmed the guard matches the copies' facts exactly and that `cast_ok`'s new form is equivalent. It found four problems, all fixed:

| Finding | Fix |
| --- | --- |
| The guarded call adds a frame. An exported recursive function (its self-calls go to its `.internal` copy) got a guard, so the call depth trap moved by one frame: Core returned 1999 where lowered Core and C trapped | Only functions whose longest call chain is provably shallow (no reachable recursion, under 256 frames) get a guard (`tests/conformance/zn_guard_depth.zn`) |
| A parameter rejected in one round got its fixed facts back in the next, so the fixpoint flipped until it gave up. Then no function in the module was guarded. `ts_guarded.ts` was therefore testing no guard at all | Rejections accumulate across rounds. The new `guarded_entries` test checks which functions get a copy |
| C names: `f.guarded` became `zf_f__guarded`, the same as a user function `f__guarded`. clang rejected it rather than miscompiling | Function names map to C one to one (`_` → `__`, `.` → `_d`, `$` → `_s`), which also keeps `<name>_body` wrappers distinct (`tests/conformance/ts_guard_names.ts`) |
| `zoni prove --lowered` could not prove an entry's call into its copy (`okInt`: 0/0 before, UNKNOWN after) | The copies' `requires` and the three encodings above. A function with a contract, like `okInt`, now gets no guard at all; `inc` in `tests/conformance/ts_guard_contracts.ts` checks that an entry and its copy are both proved trap-free |

**Also found: the engines disagreed on the call depth limit, which predates this work.** The C runtime and `zoni diff`'s interpreter trapped at 2,000 frames. The Rust and Rattle backends trapped at 1,000, and so did `zoni run`'s interpreter. A recursion 1,000 to 1,999 deep therefore returned in C and trapped in Rust. Every engine now uses `zoni_core::MAX_CALL_DEPTH` (2,000), and a unit test ties the C runtime's `#define` to it.

**Also found when merging E24: inferred invariants a second prover could not use.** The challenge work (E24) added invariants and contracts to `bench/http/headers.zn`. Together with E23's inferred invariants, Rattle could no longer prove `next_line`, `value_start` or `content_length_of`, so their contracts were left out of the proved build. There were two causes:
- A difference fact between two `usize` locals was stated as `(from as i64) <= (i as i64)`. Rattle cannot show that conversion defined, because a `usize` can exceed 2^63.
- A bound `at <= 2^47 - 2` came from lowering's own platform assumption (slices shorter than 2^47), which Rattle does not share.

Now a fact between two values of one type is stated in that type. Invariant arithmetic is mathematical, so it cannot overflow. Bounds within a factor of two of the platform limit are left out, and leaving a fact out is always sound. All seven `headers.zn` contracts are proved by Rattle again, including `bench`'s, which was not proved before.

**Open.**
- Guards are per exported function. Arguments that fail the guard (fractions, huge values, −0) take the double path with no specialization at all.
- Functions that fail their trap proof spend the whole build budget. Caching proofs by the evidence fingerprint (E7) would make repeated builds cheap.
- Node's own stack limit is not 2,000 frames, so deep recursion still differs from Node (a documented resource limit, SPEC.md).

## 2026-12-21 · E27: Strict builds and build evidence

**Problem.** Every guarantee Zoni establishes was reported, but only as prose spread over `zoni verify`, `zoni prove` and the build's messages. A build succeeded whatever its proofs said. The proved Rattle build left out a contract it could not prove and retried, which is right for producing an executable but wrong when the user asked for the contract. Nothing told partial correctness from termination, or memory safety from functional correctness.

**Built.** Two options on `zoni build` (`cli/src/strict.rs`):
- **`--evidence FILE`** writes JSON. At the top level it records the source's and the executable's SHA-256, the backend, whether lowering and trap proofs were on, the Z3 version, and the trusted base for this backend. Per function it records the Core fingerprints (E7) and five separate entries, each with what established it:
  - **Partial correctness.** Z3 on Core: every call that meets the `requires` and returns satisfies the `ensures`. The contract is established only when every non-trap obligation (clauses, well-definedness, invariants, callee preconditions, exactness) is proved, and every callee contract it assumed is established too, transitively. Each unproved obligation is listed with its line.
  - **Termination.** Claimed only structurally: no loops or recursion, and every callee terminates. Everything else says "not established; only partial correctness is claimed".
  - **Trap freedom** on Core, as `zoni verify` reports it.
  - **Memory safety of the executable.** Proved on the proved Rattle path. In C, "checked at run time", with the functions whose checks a trap proof removed (E23).
  - **The contract about the compiled code.** Proved only by the proved Rattle path. For the C and Rust backends it is "not proved: the backend's translation is trusted; the contract is proved on Core".
- **`--strict`** fails the build, and removes the executable, unless every guarantee the source requests is established. Requested means stated: `requires`/`ensures`, `panics never`, declared effects, an allocation budget. The failure kinds are named: refuted, unproved or unknown, unsupported, vacuous, assumed from a callee whose contract is not established, and, on the proved Rattle path, weakened in the compiled code. That covers a clause with no Rattle translation, no exact restatement after lowering, or one Rattle could not prove. A strict build never retries a requested guarantee away. Without Z3, a strict build fails.

The contract proofs in a build use a fixed Z3 resource budget (50,000,000 per obligation, 120 s timeout as a backstop), so the verdict does not depend on machine load. `zoni verify` was refactored so that its report and the build's evidence come from one function.

**Results.**
- `tests/strict/passes.zn` passes. `clamp` has termination "proved"; `sum_to`, a loop, has "not established".
- `tests/strict/fails.zn` fails with exactly its five planted problems, each named. Without `--strict` it builds, and its evidence lists the same five.
- The ledger's `transfer.zn` passes strict on the C and proved Rattle paths. The Rattle evidence says its contract is proved about the compiled code.
- `bench/http/headers.zn` passes a strict C build, but fails a strict proved Rattle build. Five functions have clauses about byte contents that have no Rattle translation, so they are proved on Core only. That is the intended distinction: a weaker claim is not silently accepted.
- `examples/packet/packet.ts` fails strict on its deliberately wrong `readLengthSigned`.

**Regression test.** `strict_builds` in `cli/tests/conformance.rs`.

**Adversarial review.** An independent review confirmed that no unproved, unsupported, vacuous or assumed contract got through, and that `zoni verify` was unchanged on 105 files. It also found these defects, now fixed and covered by tests:
1. **`panics never` and `effects {}` passed on recursion that always traps on the call-depth limit.** Strict passed, the evidence said "no traps", and the executable exited with "call depth limit exceeded". The effect analysis and the proof fixpoint both ignored that trap. Now a call that can recur, or a call chain as long as the limit, is a panic site with the reason (`zoni_verify::effects::depth_can_trap`), and no trap proof covers it. This changes `zoni verify` too: recursive functions no longer claim to have no reachable traps.
2. **Trap freedom was reported as proved when the proof assumed a refuted callee contract** (`b[small(x)]` with `small`'s `ensures result < 4` refuted). The C build was not affected, because its check omission already required every assumed callee to be fully proved. Now every report requires the assumed contracts to be established (`strict::contracts_established`, the same greatest fixpoint the contracts use).
3. **The source hash was read from disk after the build,** so an edit during the build was recorded instead of the compiled text. Now the loaded text is hashed.
4. **A failed strict build left the executable behind when the evidence could not be written.** Now the executable and the C file are removed before the evidence is written, and the evidence records `"removed": true`.
5. **A refuted loop invariant passed strict when the function had no contract.** Invariants now count as stated guarantees.
6. **A contract with only `requires` could never pass a strict proved Rattle build.** Without an `ensures`, the compiled code has nothing left to prove, so it now reports "nothing to prove".

A full test run then exposed a pre-existing reporting defect on the proved Rattle path. When Bazel failed with an error that named no function (here, most likely contention between two parallel proved builds on a loaded machine), every contract was left out and labelled "Rattle rejected what was stated". Strict builds still failed, so nothing was overstated, but an ordinary build lost its proved contracts to noise, under a false reason. Such a build is now retried once. If it fails again, it prints the error, and the evidence says the contracts were left out after "an error that names no function".

Smaller fixes: the trusted base names the C compiler that was used. The trap-freedom entry says "proved" or "not established", with the analysis's reachable traps listed separately. Tests: `tests/strict/review.zn` and `tests/strict/requires_only.zn` in `strict_builds`.

**Open.**
- Termination beyond loop-free code needs `decreases` clauses.
- `zoni verify --save` and build evidence use two schemas. `zoni evidence` should also check build evidence against the executable's hash.
- The TypeScript → Core translation is tested, not proved, and the evidence lists it as trusted.
- On the proved Rattle path, a contract left out of an `.internal` clone does not appear in the evidence: only the Core name is looked up.
- `strict_builds` returns early, and passes, when Z3 or Clang is missing, as the other tool-dependent tests do. It prints "skipping". Reports from full runs count those lines.

## 2026-12-21 · E28: Node and Bun native addons

**Problem.** Zoni compiled TypeScript to a native executable, but an application written in TypeScript calls functions; it does not spawn a process per call. To be adopted, the compiled code had to be callable from the same program that would otherwise run the TypeScript.

**Built.** `zoni build --target node FILE` writes `FILE.node`, a Node-API addon, and `FILE.d.ts`, its declarations (`backends/c/src/addon.rs`). Node and Bun both implement Node-API, so the same shared library loads in either with `require`. The addon contains the C backend's code, including the checks removed by trap proofs, plus generated glue per exported function:
- **Arguments are checked, not converted.** A `number` parameter accepts only a number, `boolean` only a boolean, and `Uint8Array` only a Uint8Array (a Buffer is one; a Uint8ClampedArray or DataView is not). A `.zn` integer of at most 32 bits must be an integral number in range. A 64-bit integer must be a BigInt in range. Otherwise the call throws a TypeError or RangeError before running. Extra arguments are ignored and missing ones are `undefined`, as in a JavaScript call.
- **Results.** The declared JavaScript type comes from the module *before* number lowering. A `number` result that lowering turned into an integer proved equal to it is converted back to a double. A 64-bit `.zn` integer becomes a BigInt, an `Option` becomes `undefined` or the value, and a `Vec<u8>` becomes a fresh Uint8Array copy.
- **Traps throw.** The thrown value has `code: "ZONI_TRAP"`. The call-depth trap is a RangeError, JavaScript's own class for stack exhaustion; every other trap is an Error.
- **State is per thread.** The trap target, call depth and arena are `_Thread_local` in addons (`ZN_TLS`), so worker threads can share the library. Running out of memory traps instead of exiting the host.
- **Shared memory is copied.** A Uint8Array over a SharedArrayBuffer is copied before the call, so the function reads one consistent snapshot. That is one legal behavior of the racy JavaScript. Any other Uint8Array is read in place. Its memory cannot change, be detached or be resized during the call, because no JavaScript runs during it.
- **No Node headers needed.** The glue declares the Node-API functions it uses itself (version 8). A test compiles it with `-DZN_USE_NODE_API_H -DZN_CHECK_DECLS` against the real `node_api.h`, which requires every declaration to agree with the header's and asserts the enum values. A deliberately wrong declaration fails that compile.

`zoni diff --addon` and `--addon-bun` add the addon, loaded by Node and Bun, as differential engines (`tools/addon-runner.mjs`). A Zoni trap prints as `trap: <kind>`, so `.zn` traps compare with the interpreter.

**Results.**
- Every conformance program, example and Rattle test file, 33 files in all, agrees across the interpreter, lowered Core, the native executable, the Node addon and the Bun addon, plus Node itself for the TypeScript files. That is 0 mismatches in 11,972 cases.
- `tests/addon/boundary.cjs` checks the boundary of `tests/addon/zn_boundary.zn`: ranges, BigInts, -0, NaN, detached and shared buffers, views at an offset, extra and missing arguments, traps, and four worker threads. Node and Bun print byte-identical results, recorded in `boundary.expected`.
- Cost of crossing the boundary: about 76 ns per call in Node and 140 ns in Bun, for a 10-byte buffer (`bench/sniff/README.md`).
- **Not a speed-up yet for this workload.** Called once per buffer from a JavaScript loop, `looksBinary` runs at about the speed of the JIT-compiled TypeScript (Node 4.9 s for the addon vs 3.8 s for the JIT, over 200,000 calls). Run as a whole native loop, it takes 1.9 s. With a single repeated byte, the two native ways take the same time, so the boundary is not the difference. The benchmark scans one 10 KB buffer over and over, which lets a tight native loop train the branch predictor. That artifact also flatters the earlier native rows. A corpus too large to learn is on the backlog.

**Trust.** TRUST.md has a row for the addon. The glue is tested, not proved, and so is the host's Node-API implementation. An argument whose `length` or `subarray` is overridden by a subclass behaves differently in Node than in Zoni, which reads the built-in values.

**Regression tests.** `addon_boundary` checks the declarations, the boundary script under Node and Bun, and the header. `every_engine_agrees` now passes `--addon` and `--addon-bun` when the hosts are installed.

**Open.**
- Struct parameters and results, and other typed arrays, have no JavaScript form yet. Those functions are left out with a warning.
- `usize` crosses as a BigInt, which is exact but awkward for indices.
- Packaging: a prebuilt-binary layout and a loader that picks the right `.node` file per platform.

**Addendum: defects found by an independent review, and the fixes.**
- **Shared memory read in place under Bun (memory safety).** The glue copied a Uint8Array only when `napi_is_arraybuffer` said its buffer was not a plain ArrayBuffer. Node answers false for a SharedArrayBuffer, a growable one and shared WebAssembly memory; Bun answers true. So under Bun a shared buffer was read in place while another thread wrote it. Trap proofs assume a slice does not change during the call and omit bounds checks, so a function that checks an index and then reads it again could read out of bounds. `tests/addon/race.zn` does exactly that, and under Bun it returned `table[0xffffffff]` in 121 of 600 calls in one run. Now a buffer is read in place only if two independent checks agree that it is an unshared ArrayBuffer: `napi_is_arraybuffer`, and the brand check of the built-in `ArrayBuffer.prototype.byteLength` getter. ECMA-262 makes that getter throw for any shared buffer, including one whose prototype was set to `ArrayBuffer.prototype`. The getter is captured when the addon loads, from the prototype of a fresh buffer rather than the global `ArrayBuffer`, and is held per environment in instance data. It is tested on a fresh unshared buffer (it must return the length) and on a SharedArrayBuffer (it must throw). If any step fails, for example because user code removed or replaced `SharedArrayBuffer`, every Uint8Array is copied. The review suggested `instanceof SharedArrayBuffer`, but it was not used: `Object.setPrototypeOf` defeats it, and `Symbol.hasInstance` would run user code in the middle of argument checking. Data pointers are now taken in a second phase after every argument is checked, so not even a getter replaced before load could detach a buffer that has already been taken. Regression tests: `addon_shared_memory` runs `race.cjs` (a worker flips the bytes with Atomics; 600 calls, about 0.3 s) under Node and Bun, and fails before the fix under Bun. `boundary.cjs` covers growable, WebAssembly and disguised shared memory and a resizable ArrayBuffer.
- **Arenas leaked by workers.** The `_Thread_local` arena was never freed, and growing it abandoned the old block. Blocks are now chained. After each call, and before the next, every block is freed except the newest, and that one is kept only if it is at most 256 KiB (`ZN_ARENA_RETAIN`). An env cleanup hook frees the rest when a worker's environment is torn down. The hook runs on the environment's own thread, never during a call, so it frees that thread's arena safely. With retention forced to unlimited, RSS still stayed flat under both Node and Bun, which shows the hook runs on both. Test: `addon_worker_memory` runs 16 workers that each copy 24 MiB. Before the fix the process grew by 386 MiB (Node) and 396 MiB (Bun). After it, growth is 2 MiB (Node) and 13 MiB (Bun), against a bound of 96 MiB.
- **`__proto__`.** Exports were set with `napi_set_named_property`, so a function named `__proto__` became the exports' prototype. They are now own data properties (`napi_define_properties`, writable, enumerable, configurable), which also means a setter on `Object.prototype` never runs.
- **Invalid declarations for reserved words.** `pub fn delete(class: i32, new: i32)` produced `export declare function delete(class: number, new: number)`. A reserved parameter name now gets a `_` (deduplicated). A reserved function name is declared under `zoni_<name>`, with more `_` prefixes if that name is taken, and exported with `export { zoni_delete as delete }`. The list covers the reserved words of strict and module code, plus `arguments`, `eval` and `undefined`. `tsc` 5.9 accepts the result and a consumer that imports `delete`; the test checks it with `tsc` if installed, else with Bun's parser, which rejects the old output.
- **Output paths.** The help said the addon is written to `<output>.node`, but `-o` was used as given. The help now says so: the default is FILE with the extension `.node`. The declarations go next to the output with the extension `.d.ts`. For `foo.ts` that is `foo.d.ts`, which may be the user's own file. Generated declarations start with `// Generated by zoni from `. An existing `.d.ts` without that line is no longer overwritten: the build fails before writing anything.
- **Argument errors and traps were confusable.** Range errors on arguments were RangeErrors, which `zoni diff` treats as equal to the call-depth trap. They now have `code: "ZONI_ARG"` (TypeError or RangeError as before), and the addon runner prints `argument error: ...`, which matches nothing else. Out of memory while copying an input now throws the same Error (`ZONI_TRAP`, `out of memory`) as running out during the call. Before, it threw a RangeError, the class reserved for call depth.
- **The runner compared only `String(result)`,** which hides a bigint where a number was declared, or an Array where a Uint8Array was. `tools/addon-runner.mjs` now checks every result against the declared return type: `number`, `boolean`, `bigint`, `void`, a plain `Uint8Array`, or `T | undefined`. On a mismatch it prints `type mismatch: declared T, got ...`. The comparison format the other engines use is unchanged, so -0 and 0 still print the same in every engine.
- **Call depth.** The addon traps at 2000 nested calls (`ZN_MAX_DEPTH`, shared by every engine), where Node running the TypeScript may go deeper before its own RangeError. A program that recurses more than 2000 deep and works in Node throws `ZONI_TRAP` through the addon.
- **Cost.** Each Uint8Array argument now costs one call of the captured getter. On this machine, `find` on a 10-byte buffer went from 114 to 243 ns per call in Node and from 160 to 288 ns in Bun. The figures were measured under load, so compare the ratios rather than the earlier 76/140 ns. Since the follow-up below, Node skips the getter.

**Verification of the fixes** (same reviewer). Ship: the race and leak repros, the reserved names, `__proto__`, refusing to overwrite a `.d.ts` and the argument codes all held. So did the attacks: re-entering the addon from a check, detaching or shrinking a resizable buffer during the checks, a trap after the arena grows (under glibc `MALLOC_CHECK_=3`), and the cleanup hook timing. One gap remained, inside the stated trust assumption. A byteLength getter replaced *before* the addon loads, one that throws on the load-time test and accepts shared buffers afterwards, brought Bun's out-of-bounds reads back. Node was not affected, because its `napi_is_arraybuffer` rejects shared memory anyway. The follow-up:
- **Modes.** When the addon loads, it now builds three probes: a SharedArrayBuffer, a growable one, and a shared `WebAssembly.Memory`'s buffer. Each must be shown shared, positively and negatively. The `byteLength` getter on the probe's own prototype must return the probe's size and throw for a plain ArrayBuffer. The ArrayBuffer getter must throw for the probe. A throw alone shows only "not an unshared ArrayBuffer": a check of the mode change found that faked constructors returning `{}` passed it and put Bun on the fast path.
  - If the host's `napi_is_arraybuffer` rejects all three (Node), that check alone decides on every call. No getter runs per call, and no user JavaScript either.
  - If it accepts any (Bun), the getter check stays on every call.
  - If any probe cannot be built, or is not shown shared, every Uint8Array is copied.

  The reviewer's replaced getter now fails the second and third probes, so everything is copied. Forging the probes now needs forged constructors and forged getters. That remains within the assumption that built-ins are intact when the addon loads (TRUST.md). The decision is per environment, so each worker probes its own globals. A host without `WebAssembly` (for example `node --jitless`) copies everything. Copying everything under Bun would remove that dependency, but it would cost a copy of every buffer: 27 ms per call on 64 MiB. So it is not the default.
- **Cost.** At load average 2.7, `find` on 10 bytes takes 153 ns per call in Node (243 with the getter) and 273 ns in Bun. `at` on a 64 MiB buffer takes 0.2 µs in Node and 0.3 µs in Bun, so both read in place.

The `.c` file is still written next to the output and removed afterwards unless `--emit-c` is given, as for executables, so a user's `foo.c` next to `foo.ts` would be overwritten. Fixing that, together with the executable target, is on the backlog.

## 2026-12-21 · E29: Termination measures

**Problem.** Build evidence (E27) separated partial correctness from termination, but it could establish termination only for code without loops or recursion. Every loop got "only partial correctness is claimed", even a loop as simple as a countdown. A proved `ensures` on a function that may never return says little.

**Built.**
- **Syntax.** `.zn` accepts `decreases e1, e2, ..` on `while` loops (next to `invariant`) and on functions. The clauses are integer expressions, under contract semantics (mathematical integers), compared lexicographically. A `for` loop gets the implicit measure `end - i`, which the prover checks like a written one.
- **Core and checks.** Core carries `While.dec` and `Contract.decreases`, plus `decreases_stated`, which records whether the source wrote any measure (implicit ones do not count). `zoni_core::ir::call_sccs` computes the call graph's cycles (Tarjan). The Core checker requires integer measures, and one length across a recursive cycle.
- **Proof obligations** (`compiler/prove`). Both kinds are termination obligations, kept apart from trap and partial-correctness obligations:
  - **`Decreases`** for loops. At each back edge, the measure at the start of the iteration (taken after the invariants are assumed, before the condition is evaluated) is non-negative, and the measure now is lexicographically smaller.
  - **`DecreasesCall`** for a call within a recursive cycle, inlined or not. The callee's measure on its arguments is smaller than the caller's measure on entry, which is non-negative.

  Well-definedness of a measure is not an obligation. Any total reading of its clauses is a valid measure, and compiled code never evaluates it.
- **Interpreter.** `zoni run --contracts` checks both kinds at run time and traps with "termination measure did not decrease". A refuted termination obligation is therefore replayed like every other refutation.
- **What counts as termination** (`strict::terminates`). A function terminates if it, and every function it can reach, are each fine on their own:
  - every loop has a measure;
  - a function in a recursive cycle has a measure;
  - Z3 proved every termination obligation.

  A measure proof may assume loop invariants, callee preconditions and assumed callee contracts. So wherever a measure is involved, here or in any function reachable from here, those must be established too. Loop-free, non-recursive code still terminates structurally.
- **Strict builds.** A stated measure is a requested guarantee: `--strict` fails unless termination is established, and it names the reason. Termination means every call that meets the `requires` ends, by returning or by trapping, without relying on the call-depth limit. Measures are proved on the source's Core. Number lowering drops them from the lowered code, and Rattle is not asked to prove termination.

**Results.**
- `tests/strict/terminates.zn` passes strict, with termination "proved" for every function. It covers a countdown, `gcd` by recursion, a lexicographic pair, mutual recursion with one measure, a `for` loop without a written measure, and a loop whose measure relies on a callee's established `ensures`.
- `tests/strict/terminates_fails.zn` fails with exactly 7 named failures:
  - `spin`: a measure that does not decrease. It is unproved, not refuted, because without an invariant the loop variable is unconstrained at the head, and the model's input does not fail.
  - `same`: refuted, and replayed by the interpreter.
  - `skip`: the measure relies on a refuted invariant.
  - `uses_grow`: the measure relies on a refuted callee contract.
  - `ping`: a measured function in a cycle with an unmeasured one.
  - The remaining two failures are the refuted invariant and the refuted contract themselves.
- `tests/reject/zn_decreases_bool.zn` rejects a boolean measure (ZN0102).

**Trust.** Unchanged in kind: termination is proved on Core by Z3, under the same encoding as the other proofs (TRUST.md). It says nothing about resource exhaustion, and the call-depth trap is a trap, not non-termination.

**Open.**
- TypeScript has no `decreases` syntax yet. Its loops get "not established" unless they are loop-free.
- Measures over `number` (exact-integer `f64`) are not supported.
- A loop measure could often be inferred from the loop's condition and the range analysis's facts (`n - i` for `i < n` with `i` increasing).

**Review (ninth adversarial review).** Fix first. Three confirmed defects, each with a regression test:
- **The loop measure was taken after the condition.** A condition with side effects (a call that changes an in-out argument) could move the measure, so a loop that never ends was "proved" to terminate. The prover and the interpreter now take the measure before the condition. `tests/strict/terminates_review.zn` `cond` is refuted.
- **Relied obligations were checked only for direct callees.** A measured function whose callee's callee had a refuted precondition still counted as terminating. The check is now transitive. Also, a function with no contract at all had unproved callee preconditions ignored by `--strict`; it now fails with "precondition N of `h` is refuted". `f` in the same file.
- **A call in a contract clause assumed the callee's `ensures`.** This defect is older than measures. In an invariant, measure or `ensures`, a call to a function that never returns made its vacuous `ensures` available, so the invariant became `false` and every obligation after it was "proved". The C build then omitted a bounds check that can fail. `tests/soundness/contract_call_vacuity.zn` segfaulted before the fix. A call in a contract clause is now inlined only if the callee is loop-free and not recursive (`zoni_core::ir::loop_free`), which means it returns or traps. Otherwise it is an unknown value. Its preconditions are obligations either way. The executable now traps with "index out of bounds", and a conformance test checks that. `vac` in `terminates_review.zn` is "unproved".

**Re-review (tenth adversarial review).** No false termination claim and no false trap proof. Three regressions from the contract-call change were confirmed. Each let an `ensures` be reported proved while `zoni run --contracts` fails it. Each has a case in `tests/soundness/contract_call_callees.zn`:
- **A callee that is not followed** (loops, recursion, depth) skipped its own `requires`. Now its preconditions are obligations, except where evaluating them would recurse.
- **Traps inside such a callee were no longer checked.** A clause call that is not followed now carries an obligation "the call to `g` returns without failing". It is never sent to Z3 and stays unknown ("not encoded"). So a clause calling a function with a loop is never proved well-defined, and its `ensures` reads "only where the clause is defined". That is weaker than before the change, whose proofs for such calls could be vacuous.
- **The interpreter ran a callee called from a clause with contract arithmetic,** while the prover assumed its machine-typed result. Callees now run with machine arithmetic in the interpreter too, as the prover inlines them.

The review also found older crashes, now fixed:
- A `requires` that calls its own function (directly or through another) overflowed the prover's stack. A callee's preconditions are now evaluated with the callee on the prover's stack, so the nested call is opaque.
- Replaying a counterexample that recurses to the call-depth limit overflowed a prover thread's 2 MiB stack (`zoni verify`, `build --strict`). Prover threads now get 1 GiB, as the main thread does.

A check of those fixes found two more defects, both older than E29:
- **A clause call past the inlining depth got a value in its type's range.** Clause arithmetic is mathematical, so `h(x + 1)` with `fn h(y: u8) -> u8 { y }` is 256. Five frames down, a callee's assumed `ensures h(x + 1) > 255` therefore became false, the rest of the caller was "proved", and the C build segfaulted on an omitted bounds check. A value standing in for a call in a clause is no longer assumed to fit its type.
- **A constant right shift in a clause wrapped its operand.** It went through bit-vectors, which wrap an out-of-range value: `(x + 1) >> 1` was 0 for `x == 255`, where the interpreter computes 128. In clauses, and in callees inlined from them, right shifts (`>>` and `wrapping_shr`) are now floor division. Left shifts and bitwise operators keep the bit-vector form, because their low bits depend only on the operands' low bits, as in the interpreter.

Both are cases in `tests/soundness/contract_call_callees.zn`.

A third check found the same kind of mismatch in three more operations, also older than E29. The first again ended in a false trap-freedom claim:
- **`as f64` trusted the integer's type.** For types up to 32 bits, the prover encodes the conversion as an exact integer with the type's bounds. In a clause the value can be out of range, for example 2^60 + 1 as a `u32`, and the interpreter rounds it. Past the inlining depth, the same clause read a fresh float instead, and both bounds rounded to one double. The callee's `ensures` became contradictory in the caller. `zoni verify` and `--strict` then claimed `panics never` for a function that always traps (`tests/strict/clause_numbers.zn`). In clauses, and in callees inlined from them, the exact form now carries an `Exact` obligation (|v| ≤ 2^53), and its bounds are ±2^53 rather than the type's. So the callee's contract is no longer established. One exception: a converted element read (`xs[i]`, `js_index`) keeps its type's bounds. Every read already assumes its element is in range, and Core has no way to store an out-of-range element. Without the exception, `tests/soundness/ts_loops.ts` `indexOf` lost its proof.
- **A negative `wrapping_shl` amount** (possible only in a clause): the interpreter used `%`, the prover a Euclidean remainder. Both use the Euclidean remainder now.
- **A sub-slice's start** was not required to be non-negative. Below zero is possible only in a clause, and the interpreter traps there.

Each is a case in `tests/soundness/contract_call_callees.zn`. The reviewer also checked these against the interpreter, on out-of-range values, and found them to agree:
- arithmetic, division and remainder;
- bitwise operators and `<<`;
- wrapping and saturating arithmetic;
- integer casts and `f64` → integer;
- indexing, `unwrap` and comparisons.

Also changed: an interpreter measure whose evaluation traps is skipped rather than reported, matching the prover (well-definedness is not an obligation). `FnProof::all_proved` now includes termination obligations. Trap proofs use `proved_except_termination`, because a trap proof does not depend on termination.

## 2026-12-21 · E30: A strict JSON validator as a demo workload

**Hypothesis.** A realistic, publishable workload, a strict RFC 8259 JSON validator over bytes written as ordinary TypeScript in the native subset, can be shown correct against `JSON.parse` on every engine, proved free of traps by Z3, and compiled to code that competes with a hand-written Rust validator. Where the subset or its analyses get in the way, the workload should say precisely where.

**Built.**
- `examples/json/json.ts`: `validateJson(data): boolean` and `jsonDepth(data): number` (deepest nesting, or -1). Written independently. One token loop (`scan`) with a `state` for what may come next, strings, numbers and literals scanned inline, and the container stack as a bit stack in eight 32-bit locals (`top`, `s1`…`s7`), one bit per level.
- `examples/json/corpus.mjs`: a deterministic corpus generator with the oracle, `JSON.parse` behind `new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })`, which accepts exactly RFC 8259 texts in well-formed UTF-8. `examples/json/corpus.tsv` is its fixed corpus (9,562 cases, 883 valid texts), and `examples/json/difftest.py` runs either corpus through every engine.
- `json_validator_corpus` in `cli/tests/conformance.rs` (Core and lowered Core in-process, then the C build and Node when installed, against the expected answers), and `examples/json` in `every_engine_agrees`.
- `bench/json`: deterministic inputs (`inputs.py`), a hand-written Rust validator (`reference.rs`), serde_json in two configurations (`serde/`, built offline from the local registry), JSON.parse harnesses for Node and Bun, and `run.py`. `bench/README.md` indexes the three benchmarks.

**Decisions.**
- *Depth limit 256.* The subset has no arrays and no element assignment, so an explicit stack must live in a fixed set of locals. Recursion would be limited by the 2,000-frame call depth anyway, and any recursion rules out the trap-freedom claim (E27). RFC 8259 section 9 allows a limit. serde_json's default is 128. Node has none, so the oracle rejects texts deeper than 256 itself, with a depth it counts independently.
- *Byte order mark rejected*, as `JSON.parse` does once `ignoreBOM: true` keeps it (section 8.1 allows ignoring it). *Lone surrogate escapes accepted* (`"\ud800"`): the RFC's grammar allows them, and so does `JSON.parse`. *Duplicate keys accepted.* *Raw UTF-8 validated strictly* per RFC 3629's table.
- *No value count.* A `jsonValues` counter (incremented per value) stayed a double after lowering, and Z3 could not prove `values++` exact in the full loop even with `invariant values <= i && i <= n`. A reduced loop with the same invariant does prove, so the cause was not isolated. The counter was dropped rather than kept unproved.

**Correctness.**

```sh
python3 examples/json/difftest.py fixed   # 9,562 cases
python3 examples/json/difftest.py full    # 368,260 cases
```

| Corpus | Cases | Valid | All agree | Each matches the oracle |
| --- | ---: | ---: | --- | --- |
| fixed | 9,562 | 883 | Node (the TypeScript), Core, lowered Core, C, Rattle dialect via `rustc`, Rattle `-O3`, proved Rattle (`zoni diff --native --rust --rattle --rattle-proved`) | C, Bun, Core and lowered Core (`cargo test`), Node, `bench/json/reference.rs` |
| full | 368,260 | 40,981 | Node, Core, lowered Core, C, `rustc` | C, Bun, `reference.rs` (on its 354,287 `validateJson` cases) |

The full corpus has every input of one and two bytes, every lead/second-byte pair of a four-byte UTF-8 sequence, every byte after a backslash and in each `\u` position, 1,386 number shapes in three contexts, nesting at every depth to 299 and at 400, 512, 1,000, 5,000 and 100,000 with five container mixes and wrong closers around the 32-level word boundaries, 6,000 generated documents, every prefix of 400 of them, and 240,000 byte mutations. No case disagreed. The full run took 1 min 41 s at load average 8–9.

**Proofs** (Z3 5.5.0).

| Command | `scan` | Every function |
| --- | --- | --- |
| `zoni prove examples/json/json.ts` (Core) | 104/104 | all proved |
| `zoni prove --lowered examples/json/json.ts` | 617/617: 35 bounds, 47 `+` and 39 `-` overflow, 113 conversions, 371 loop invariant (inferred and stated), 12 well-definedness | all proved |

- After lowering, every position, the depth and the stack words are `i64`, and all 35 byte reads are plain indexing that lowering showed in bounds. Z3 proves every trap obligation, so `zoni build` compiles all six functions without their checks: 119 checks become `__builtin_unreachable()`. `--no-trap-proofs` keeps them.
- `zoni build --strict --evidence` passes on the C backend. Per function the evidence says: trap freedom proved, effects none, allocations 0, `jsonDepth`'s `ensures` (an integer in `[-1, 256]`) proved on Core, memory safety "checked at run time, except where proved" with the checks omitted under the Z3 proof, the compiled-code contract "not proved" (the C backend is trusted), and **termination not established** (loops). The contract says little about correctness, which rests on the differential tests.
- `--backend rattle --proved`: Rattle proves the executable free of undefined behavior in 28 s. It could not prove `jsonDepth`'s restated `ensures` about the compiled code, so the strict build fails, naming the weakened contract, and a non-strict build leaves the clause out and says so.
- The source proof needed stated loop invariants (`i >= 0 && i <= n` in all six loops, and `depth <= deepest <= 256`) and guards written `i >= n - 5` rather than `i + 5 >= n`: Core allows slices of 2^53 − 1 bytes, where `i + 5` is not exact. The lowered proof uses lowering's 2^47 platform bound and did not need either.

**Benchmark** (`bench/json/README.md`). On a shared machine at load 6–15, the validator with checks proved away ran at 0.63–1.23× a hand-written Rust validator's throughput in one run, and 0.51–0.96× in another, depending on the input. Keeping every check cost up to 2.5× on the real devtools file (361 vs 891 MB/s). The same TypeScript under Node's or Bun's JIT ran at about 0.4–1.0× the native build. These figures are indicative until rerun on an idle machine.

**Gaps found.** Each is recorded in docs/COMPATIBILITY.md ("Gaps found by workloads"). The first version used `skipWs`, `scanString`, `scanNumber` and `scanKey` helpers returning the next position, a mode parameter `scan(data, what)` and a `utf8Length(data, i)` helper with a `requires`. It translated and was correct, but:

1. **Parameter facts never converge when a result feeds its own argument.** In

   ```typescript
   function skip(data: Uint8Array, start: number): number {
     "use native"
     let i = start
     while (i < data.length && data[i]! === 32) i++
     return i
   }
   export function words(data: Uint8Array): number {
     "use native"
     let i = skip(data, 0)
     let n = 0
     while (i < data.length) { n++; i = skip(data, i + 1) }
     return n
   }
   ```

   `skip`'s `start` stays `f64`. `lower_fixpoint` starts from ±(2^47 − 1) and requires the observed facts to equal the assumed ones. Each round the observed lower bound rises by one (`ZONI_DEBUG_NUMBERS=1`), so no round matches, and after 8 rounds nothing in the module is specialized. The helper-based validator ran at 49–121 MB/s against 234–659 MB/s for the final one (single quick runs, load 13–20). Accepting a post-fixpoint (observed within assumed, which the same induction on call depth justifies) made positions `i64` and doubled its speed in a trial, but its reads still were not proved in bounds (the lower bound stayed −2^47), and the change was not kept: it alters number lowering, which needs an adversarial review (STATE.md).
2. **A `requires` on a specialized function is dropped.** `utf8Length(data, i)` with `"requires i >= 0 && i < data.length"` loses the clause after lowering (restate.rs gives parameters no restatement), and `zoni prove --lowered` reports REFUTED with `i = -1`, an input the `requires` excludes. The function keeps its checks. Reduced: `at(data, i)` called from a `for` loop.
3. **A specialized parameter's range is an invariant but not a `requires`.** `count(data, what)` called with 0 and 1 gets `invariant 0 <= what <= 1` in its lowered loop, which `zoni prove --lowered` refutes on entry with `what = 2` (UNKNOWN in the full validator). Both 2 and 3 report a refutation for a call no caller can make. Specialized parameters' facts should become `requires` that callers prove, as guarded copies' do (E26).
4. **ZT0302**: an element read cannot be passed to a `number` parameter, even right after `i < data.length` (`isDigit(data[i]!)`). **ZT0301**: `c !== undefined` narrows a `const`, not a parameter. The validator's byte classes take `number | undefined` and copy the parameter into a `const`.
5. **No arrays**, so no explicit stack (above).

**Defects found.**
- *Fixed:* the C executable's batch protocol read lines with `fgets` into a 1 MiB buffer and split longer lines into several cases. The 100,000-deep case (a 2.4 MB line) produced 7 extra answers; `zoni diff` caught it by the result count. It now uses `getline`. Regression test: `native_batch_lines_of_any_length`, which fails before the fix.
- *Open:* the Rust and Rattle backends' executables do not read `@file` or `-` byte arguments. Any argument without `hex:` becomes its own UTF-8 bytes, so `validateJson @x.json` silently validates the seven bytes `@x.json`, where the C executable and `zoni run` read the file. The benchmark passes its inputs as `hex:` on stdin for every Zoni executable. A fix touches the code Rattle proves, so it is left for its own change.
- *Not Zoni's:* serde_json 1.0.157's `from_slice::<IgnoredAny>` accepted 13,898 corpus inputs with invalid UTF-8 inside strings (it skips the bytes of an ignored string without checking them). With `str::from_utf8` first, it matches the oracle except for the 70 cases nested deeper than 256, which it accepts with its depth limit disabled.

**Open.**
- The three lowering and proof gaps above, in that order of payoff. Each has a reduced reproduction here.
- Termination: the validator's loops all advance `i` or return, but TypeScript has no `decreases` syntax yet (E29), so termination is not established.
- `jsonDepth`'s contract is weak. A stronger, still checkable one (`2 * result <= data.length`) needs an invariant relating `deepest`, `depth` and `i` across every inner loop.
- Rattle could not prove the restated `ensures`.

## 2026-12-21 · E31: Parameter facts: post-fixpoints, stated ranges and restated `requires`

**Problem.** A JSON validator written with position helpers (`skipWs`, `scanString`, `scanNumber`, `scanKey`, each returning the next position, and a mode parameter `scan(data, what)`) found three gaps in interprocedural specialization (the JSON workload's journal draft, "Gaps found", items 1–3):

1. **The parameter-fact iteration never ended when a result feeds its own argument.** In `i = skip(data, i + 1)`, where `skip` returns a position at or after its argument, `lower_fixpoint` started from ±(2^47 − 1) and required the observed facts to equal the assumed ones. Each round the observed lower bound of `start` rose by one, so after 8 rounds the iteration gave up and *nothing in the module* was specialized. Every position stayed `f64`, and the validator ran 3–5× slower than a version without helpers.
2. **A `requires` over a specialized parameter was dropped.** `restate.rs` never restated a parameter (E21), so a function whose `requires` mentions one lost its whole contract after lowering. `zoni prove --lowered` then refuted `at(data, i)` with `i = -1`, an input its `requires i >= 0 && i < data.length` excludes.
3. **A specialized parameter's range was a loop invariant but not a `requires`.** `count(data, what)`, called with 0 and 1, got `invariant 0 <= what <= 1`, which `zoni prove --lowered` refuted on entry with `what = 2`, an argument no caller passes.

Reduced repros: `tests/conformance/ts_param_facts.ts` (`words`/`skip`, `total`/`at`, `spaces`/`count`, plus `wordsBack`/`back` and `drift`/`dec`).

**Built.**

*The iteration accepts post-fixpoints* (`lower_fixpoint` in `compiler/codegen/src/numbers.rs`). A round lowers the module under assumed facts `A` and observes `O`, the hull of each argument's range over all call sites, under the same assumptions. The round is accepted when every assumed range is met: `O(f, p)` is an exact integer range within `A(f, p)` (`covers`). Equality is no longer required. Candidates are chosen so the iteration ends:
- Until a post-fixpoint is found, ranges only widen: a range the observations leave jumps outward to the next threshold (±2^31, ±(2^47 − 1), ±2^53, …), and a parameter observed as a non-integer loses its fact. Parameters assumed nothing about stay so.
- From a post-fixpoint, the next candidate is what was observed (narrowing). A bound that tightened in two consecutive accepted rounds jumps to the next threshold past it (−1, 0, 1, 255, 65535, 2^31 − 1, …). For `skip`, the lower bound goes −2^47 + 1 → −2^47 + 2 → −2^31 → −1 → 0 in five rounds, and the sixth is an exact fixpoint. A jump that is not a post-fixpoint is undone, and narrowing continues without jumps.
- The result is the last accepted round, at most 16 rounds in all (8 before). With none, nothing is specialized, as before.

*Each specialized parameter's range is a `requires`* (`state_param_facts`). After lowering, an internal function gets `lo <= p && p <= hi` for each specialized parameter, ahead of its own `requires`. Bounds within a factor of two of the platform's length limit are left out (`stated_bounds`), as for inferred invariants (E23, E26): they come from the platform assumption, which Z3 and Rattle do not share, so a caller passing `i + 1` for `i < len` could not prove them. `Contract::specialized` counts these clauses. A guarded clone's range (E26) stays an ordinary `requires`.

*A `requires` over a specialized parameter is restated* (`restate.rs`). Within a `requires` only, a specialized parameter is restated as the `i64` it became, over its stated range (with an omitted bound widened to ±2^53, the range of any retyped value). In an `ensures` or a loop invariant a parameter is still never restated: E21's finding stands, since such a clause would be proved for the module's integer calls and read as proved for every double.

*The prover inlines a callee that has no `ensures`* (`compiler/prove/src/lib.rs`, `call`). Before, any `requires` made a call modular, and a modular call to a function without `ensures` knows nothing about its result. Such a callee is now inlined like one without a contract (up to the same depth, and never when recursive), and its `requires` are obligations at the call (checked, not assumed). The first version did this only for callees whose `requires` were all lowering-stated ranges; review 14 showed that a callee with a restated source `requires` then became modular and cost its caller the trap proof (`readTwo` in `ts_param_facts.ts`). This applies to source modules too, where a callee with only a `requires` is now inlined rather than called modularly.

*Reports.* A Rattle-proved contract of a function with stated ranges says "only for the module's own calls" in the build output. In build evidence and `--strict` (`ranges_established` in `cli/src/main.rs`), such a contract counts as established only when Z3 proves, on the lowered module, that every call meets the ranges. Exported entries are not callers here: the guarantee holds for calls into the module that meet the entries' own `requires`. A caller counts when its contract obligations (invariants and callee preconditions included) are proved, every contract it assumed is established, and, for an internal caller with a `requires`, every caller of it counts too (greatest fixpoint). Otherwise the contract is "partly proved", the strict build fails, and the reason names the callers (review 14).

*`zoni run --lowered`* runs the code after number lowering. With `--contracts`, the interpreter also checks the `requires` and loop invariants that lowering stated, so they can be tested on real inputs, not only proved.

**Why a post-fixpoint is sound.** What the lowered code of a specialized function relies on is exactly this: on entry, each specialized parameter holds an exact integer in `A(f, p)`. Claim: in every run that starts at an exported entry, every activation of every function meets `A`, and every activation that returns gives a value in the return range computed under `A`. By induction on the order of call and return events:
- An exported entry assumes nothing. A guarded clone is called only from its entry, after the run-time test that establishes its fixed facts.
- A call to `f` at site `s` happens in a caller activation that started earlier, so (induction) its own entry facts held. The analysis of the caller under `A` is then valid for that activation up to `s`, given that every callee value it used came from an activation that returned earlier, whose return lies in its range (induction). So the argument lies in the range the analysis observed at `s`, which is within `O(f, p)` ⊆ `A(f, p)`.
- A return from an activation whose entry facts held lies in the return range computed under `A`, by the same validity.

A call the analysis finds unreachable under `A` records no observation, which is consistent: by the claim, that code is unreachable in every run. (Dead statements are replaced by a trap loop. A dead branch of `c ? a : b` stays, and before review 14 its calls were still observed, as non-integers, which lost precision only.) Recursive functions get no facts and no integer return, as before. Nothing in the argument depends on how candidates were chosen, so widening, narrowing jumps and the round limit cannot affect soundness. They only decide which assumptions are tried, and a round that is not a post-fixpoint is discarded. Parameters rejected in any round (reassigned with a non-integer) stay rejected. An accepted round never assumes a fact for one: a rejected parameter is observed as having none, so `covers` fails.

**Why the stated ranges and restatements are sound.**
- The stated ranges are a consequence of the post-fixpoint, with bounds left out. Leaving a bound out weakens a `requires`: the function's proof assumes less, and each caller's proof checks less. They are obligations at every call in `zoni prove --lowered`, modular or inlined, so a trap proof that assumes them is used only where callers proved them. The check omission (E23, E26) already handles this: a function with a `requires` qualifies only if every function that calls it qualifies. So no Z3 result that decides a check omission takes an assumption from the lowering's analysis. Rattle's proofs do assume the ranges (next point), and the first version reported such a contract as proved in strict builds without anything establishing them. That claim went beyond the proof, and review 14 found it. Strict builds and evidence now require Z3 to establish the ranges first (*Reports*).
- A restated `requires` means what the source clause means, for every argument the stated range admits that is an exact integer form (every value of a retyped variable is one, |v| ≤ 2^53). That is the same argument as for retyped locals (E19): comparisons agree, and `+`, `-` and `*` agree where an interval keeps the exact result within ±2^53. Only the stated bounds feed those intervals, so the restatement does not rely on bounds the `requires` does not state.
- Rattle sees the stated ranges as hypotheses of each `ensures` and invariant (`requires → clause`). Rattle does not check callers. So a Rattle-proved contract of a specialized function holds for calls that meet the ranges. The build report says so, and strict builds count it only where Z3 proved the ranges at every call. Memory safety does not depend on them: an implication gives Rattle nothing to prove a bound with. This covers a weakness older than this entry. A specialized function whose `ensures` does not mention the parameter (`ensures result >= 0` on `return x * x`, with `x` specialized to 3) was restated and could be Rattle-proved while Z3 refutes it on the source with `x = NaN`. The source contract is still checked only on Core, and `--strict` still requires it there.
- Inlining a callee that has no `ensures` instead of calling it modularly loses nothing: a modular call assumed nothing about the result, while inlining executes the callee's body exactly. Neither assumes the callee's `requires`; both check them at the call.

**Results.**
- `tests/conformance/ts_param_facts.ts`: `skip` and `back` get `i64` positions with `requires 0i64 <= start` (and `end`). `skip`'s read is proved in bounds. `count`/`pick` require `0 <= what <= 1`. `at` keeps `requires (i >= 0i64) && (i < (data.len as i64))` after its stated range. `dec`, whose argument falls without limit, alone stays `f64`; before, it cost the module every specialization. `zoni prove --lowered` proves `skip`, `back`, `at`, `count` and `spaces`, and refutes nothing. Before, in the separate repros, `at` and `count` were refuted (in this combined file, `skip` stopped every specialization, so there was nothing to refute). `total` keeps one open obligation about its `f64` sum.
- The helper validator: every position is `i64`, and lowering proves each of its 40 element reads in bounds, with none left checked (before: none of 41 proved, every read went through `js_index`). `zoni prove --lowered` proves `skipWs` (19/19), `utf8Length` (35/35), `scanString` (90/90) and `scanNumber` (97/97), and refutes nothing. `scanKey` (139/143) and `scan` (800/827) keep open obligations. Before, everything was `f64`: `scan` was 395/413, and the helpers were trivially proved.
- Across every other conformance, example, benchmark, Rattle and soundness program, lowering is unchanged except for added `requires` (`specialize.ts`, the HTTP examples, `ts_contracts.ts`'s `scaled`, and `ts_review2.ts`'s `addSix`, whose `requires x >= 0` is now restated rather than dropped).
- `zoni diff --native --rust`: 772 cases for `ts_param_facts.ts`, 300 each for the five repros (`d.ts` is the ZT0302 rejection, item 4, not this entry's), 6,000 generated cases for the helper validator, and 10,162 cases including the JSON workload's 9,562 corpus inputs. No mismatches. Each of the 9,562 corpus inputs also ran through the lowered helper validator with `zoni run --lowered --contracts`: every stated range, restated `requires` and inferred invariant held, and every result matched the source interpreter's.

**Benchmark** (`bench/params/run.py`, which builds `bench/params/helpers.ts` with each given `zoni` binary and interleaves the runs). The helper validator checks a deterministic 25,035-byte JSON text, 10,000 times, alternating the full text and the text without its last byte. Wall time over 9 runs, on an Intel Core i7-10750H with 12 threads, at load average 5.2–5.8 (other jobs were running):

| Build | min | median | max | median throughput |
| --- | --- | --- | --- | --- |
| before (main 65105c2) | 2098 ms | 2139 ms | 2305 ms | 117 MB/s |
| after | 665 ms | 695 ms | 722 ms | 360 MB/s |

About 3.1× faster at the median. A second run at load average 15–18 gave medians of 3267 ms and 969 ms (3.4×). The "before" build is `f64` code, whose checks Z3 omitted, since the double code has few obligations. The "after" build is integer code that keeps its checks: its helpers now have a `requires`, and their callers (`scan`, `validateJson`) are not proved. This is one input on one machine.

**Trap proofs.** Building every program in the comparison above, against main 65105c2 (after the review 14 fixes): `clampIndex.internal` (`specialize.ts`) and `rotlOf` (`ts_infer_return.ts`, from inlining a callee that has only a `requires`) are newly proved trap-free. Five helpers of the validator (`skipWs`, `utf8Length`, `scanString`, `scanNumber`, `scanKey`) five functions of `ts_param_facts.ts` (`skip`, `back`, `at`, `pick`, `h`) and three of `ts_ranges.ts` (`anyHighWord`, `classAfterSpaces`, `skip`) lose their omitted checks. In each, the "before" code was the unspecialized `f64` code, and the integer code is correct only for the arguments its callers pass, which their proofs must show. No program whose lowering was unchanged lost a proof.

**Open.**
- *The callers' proofs.* Where `scan` and `scanKey` fail, the cause is a result crossing a call: `i = skipWs(data, i)` followed by `data[i]`. The prover inlines `skipWs`, but the caller's code after an inlined call is not conditioned on the callee having returned, so the facts its loop exit gives (`i >= start`, `i >= 0`) do not reach the caller. Two remedies, each needing its own review: carry the callee's return condition into the caller's path condition in the prover, or state each integer return range as an `ensures` of the lowered function, which callers would assume.
- *Check omission through unproved callers.* A function whose `requires` its callers established, but whose callers fail on unrelated obligations, keeps its checks. A finer rule would accept a caller's proved `requires` obligations when everything that proof assumed (its invariants, its own `requires`, callee contracts) is established.

- *Docs to update at merge:* STATE.md (WS4: "parameter facts as post-fixpoints with stated `requires` (E31)", `bench/params`; backlog item 7: the inlined-call return condition above) and STATUS.md (the number lowering row). They are left alone here because they conflict with main.

**Independent adversarial review (the fourteenth).** No miscompile across about 495,600 fuzzed cases and native runs, and the verdict was to ship after three fixes. Each has a regression test:

| Finding | Fix |
| --- | --- |
| **A claim beyond the proof.** With `--backend rattle --proved --strict`, a specialized function's compiled-code contract read "proved", and the strict build passed. Rattle proves `stated ranges → clause`, and nothing in that build proved that the module's callers meet the ranges: they rested on the lowering's analysis. The first version of this entry said nothing a proof assumes came from the analysis, which was false for this path, and TRUST.md's "a proved clause holds for every call that returns" overstated it | Build evidence and strict builds prove the lowered module with Z3 and count the contract only when every call meets the ranges, from callers whose own proof assumptions are established (`ranges_established`). Otherwise it is "partly proved", and the strict build fails with the callers named. TRUST.md's Rattle row now says what is proved. `tests/rattle/ts_ranges.ts` in `rattle_proves_contracts`: `classAfterSpaces`, whose range only the analysis knows, fails strict, and `classAt`, called from a loop whose invariant gives Z3 the range, is "proved" |
| **A trap-proof regression.** A callee with a source `requires` and no `ensures` became modular once the `requires` was restated, and its caller lost its proof (`readTwo` kept every check) | The prover inlines every callee without an `ensures`, with its `requires` as obligations at the call (`readTwo` in `ts_param_facts.ts`, asserted in `param_facts`) |
| **"Records no observation" was not true for a dead `?:` branch.** It was still analyzed, under an unreachable environment, and its call was observed as a non-integer. This lost precision only | A call under an unreachable environment records no observation (`viaLiveBranch`/`h` in `ts_param_facts.ts`: `h` is now specialized) |

After the fixes: `zoni diff --native --rust` agrees on the reviewer's nine repros, the gap repros, `ts_param_facts.ts` (2,127 cases), `ts_ranges.ts` (600) and the helper validator with the corpus (10,162). No mismatches.

## 2026-12-21 · E32: TypeScript termination measures

**Problem.** E29 established termination for `.zn` loops and recursion through `decreases` measures, but TypeScript had no syntax for them, and measures over `number` were not supported. Every TypeScript loop and recursive function was "termination not established", the JSON validator's (E30) included.

**Built.**
- **Syntax** (`compiler/typescript`). A directive string `"decreases e1, e2, .."`, in a loop body next to `"invariant .."` (the two kinds in any order, before the first other statement), and after `"use native"` next to `"requires"`. The clauses are `number` expressions under the existing TypeScript contract semantics, compared lexicographically. A loop or function states at most one measure. A function measure is over the parameters' values on entry, and is rejected with a default parameter, as `requires` is. Booleans, element reads (`number | undefined`), lists that do not parse, a second measure, and a `"decreases"` after a loop body's first statement are rejected with `ZT0401`. A loop body's `"decreases"` is recognized whatever its spacing (`" decreases x"`, `"decreases\tx"`, `"decreases"` alone), so a measure is never silently ignored: a requested guarantee that disappears would let `--strict` pass without it. `decreases_stated` is set by either kind.
- **Core.** A measure clause may now be `f64`. Its meaning (SPEC.md): where the measure must decrease, each clause's value before is a natural number (`f64`: finite, integral, non-negative, `-0` as zero), and the value after is lexicographically smaller, compared by value. The checker accepts integer and `f64` clauses. `zoni_core::ir::MeasureValue` and `measure_decreases` implement that meaning for the interpreter, with unit tests for NaN, the infinities, `-0`, fractions and rounding past 2^53.
- **Prover** (`compiler/prove`). A measure is read as a `Measure`: one value per clause (an integer term, an exact-integer shadow `Num`, or a `Float64` term) and the condition `exact` under which that reading is the clause's value (the `Exact` conditions of its exact-integer steps, kept rather than dropped). At each back edge and each call within a recursive cycle there are now two termination obligations:
  - **`MeasureInteger`**: both readings, before and after, are exact, and each clause before is an integer (a `Num` is not NaN; a `Float64` term is finite and integral);
  - **`Decreases` / `DecreasesCall`**, as in E29: before is non-negative and after is lexicographically smaller, compared per clause in its own domain (integers, the shadows, or IEEE `fp.lt`/`fp.eq`, so NaN is never smaller or equal and `-0` equals `+0`).

  For an integer measure (`.zn`), `MeasureInteger` is trivially true and not emitted, unless the measure converts an integer to `f64`.
- **Interpreter.** A `number` clause is evaluated as JavaScript evaluates it and checked by `measure_decreases`: a NaN, infinite, fractional or negative value before a completed iteration traps with "termination measure did not decrease", so refutations of `MeasureInteger` replay. Measures are evaluated only under `--contracts`, and a call made while a clause or a measure is evaluated checks no measure (review, below).
- **Number lowering** drops every measure on entry (`without_measures` in `numbers.rs`), function measures included, before clones and guarded copies are made. A `number` measure kept on a function whose parameters became `i64` would be ill-typed Core. E29 already dropped loop measures there. `decreases_stated` is kept; it describes the source.
- **Strict builds and evidence.** Unchanged in kind: `strict::terminates` (E29) applies to TypeScript functions as to `.zn` ones, and the evidence reports termination per TypeScript function. The reason it names is now a refuted termination obligation when there is one, else the first one not proved.

**Decisions about `number`.**
1. *A measure is the value JavaScript computes.* TypeScript contract expressions are IEEE expressions (invariants, `ensures`), and the interpreter checks measures by evaluating them. A mathematical reading (exact integer arithmetic on the shadows, as `.zn` reads its integers) would also be a valid termination argument, but `zoni run --contracts` would then trap on runs the prover called fine; the E29 re-review counted each such disagreement as a defect. `tests/soundness/ts_measures.ts` `rounding` is the case: `data.length + 2^53 - i` decreases as an integer, but with three bytes `3 + 2^53` and `2^53 + 4 - 1` are both `2^53 + 4`. The mathematical `Decreases` obligation is proved there; `MeasureInteger` is not, and the interpreter traps.
2. *Never assume a `number` is an integer.* Integrality, finiteness and non-negativity are obligations where the measure must decrease. They are not assumed anywhere: not at the loop head, and not from the clause's static type.
3. *Use the exact-integer shadow where it is the value.* Most measures (`data.length - i`, `j - i`, a countdown) are integers in linear arithmetic, which Z3 decides in milliseconds. The shadow is used only under `exact`, the same `|v| <= 2^53` conditions that elsewhere are `Exact` obligations.
4. *No implicit measure for `for` loops.* `for (let i = a; i < b; i++)` need not end with doubles: `b = Infinity`, or `a = 2^53`, where `i++` leaves `i` unchanged. Inferring `b - i` would need exactly the obligations a written measure has, and a failure would then report a measure nobody wrote. Left out, and documented.
5. *`.zn` is unchanged*: its frontend still accepts integer measures only (`ZN0102`), although Core now accepts `f64` ones.

**Soundness argument** (for the review). Let `V(σ)` be the tuple of a loop measure's values in state `σ` as the interpreter computes them (IEEE values for `number` clauses, mathematical integers for integer ones). Let `σ_0, σ_1, ..` be the states at the loop head, after the invariants hold and before the condition runs, at the start of the iterations that go back to the condition. The claim is that there are finitely many of them.
- *The obligations cover every such state.* The loop cut havocks what the loop writes and assumes the invariants. That covers every `σ_k` once the invariants are established (entry and preservation). A loop-carried `number` that enters as an exact integer is read as a shadow at the head, which is justified by the `Exact` obligations at every back edge. `strict::terminates` (E29) requires every contract-kind obligation of a function whose termination involves a measure to be proved, and every callee contract it assumed to be established. That includes invariants, callee preconditions, well-definedness and `Exact`. So does every function from which such a function is reachable. `halfSteps` in `tests/soundness/ts_measures.ts` (`i += 0.5` from `let i = 0`) is the case where only that `Exact` obligation can fail.
- *The readings are the values.* Let `R_h(σ_k)` be the reading at the head and `R_b(σ_{k+1})` the reading at the back edge. Each is a value per clause, built from the state's values by steps that are IEEE operations on `Float64` terms, or integer operations on shadows. A shadow step equals the IEEE operation when its operands are exact and its result is within 2^53, which is what `exact` states. `MeasureInteger` requires `exact` of both readings, so `R_h(σ_k) = V(σ_k)` and `R_b(σ_{k+1}) = V(σ_{k+1})`.

  Both readings need it. They are separate symbolic evaluations of one expression, and a variable can be a `Float64` term at one and a shadow at the other. Without exactness after, `Decreases` could compare a mathematical result that the next iteration's value does not equal.
- *The values descend in a well-founded order.* `MeasureInteger` makes each clause of `V(σ_k)` an integer, and `Decreases` makes it non-negative, so `V(σ_k)` is in ℕ^n. `Decreases` also gives `V(σ_{k+1}) <lex V(σ_k)`. The lexicographic order on ℕ^n is well-founded, so the sequence is finite. Only the value before must be a natural number: the last value after may be negative or fractional, because a state where it is the head value either never completes an iteration or meets the same obligations there.
- *Recursion.* The same argument applies to a chain of nested calls within one call-graph cycle. Before is the caller's measure on entry; after is the callee's measure on the arguments, which is the callee's own entry reading with the same exactness. The callee's entry reading uses fresh `Float64` parameters.
- *Calls in a measure.* A loop-free callee is inlined: a function of the state. Any other callee is a fresh, unconstrained value at each reading, independently at the two readings (its arguments can differ between them, so its real values can too). The obligations are proved for every choice of those values, so they hold in particular for the values the real calls return, whatever those are. Nothing relies on the two readings of a call agreeing. A measure's well-definedness is not an obligation (E29): any total reading is a valid measure.
- *What is claimed.* The obligations are proved under the function's `requires`, so termination, like partial correctness, holds for every call that meets the `requires`, and only for those. `countdownFloor` is proved, yet `countdownFloor(Infinity)` runs forever, in Node too; the evidence's `means` says so.
- *The compiled code.* Measures are dropped by number lowering and never evaluated. Termination is proved on the source's Core and holds for the compiled code exactly as far as the compiled code computes what Core says. That part is tested (`zoni diff`), not proved, as for every other source proof (TRUST.md).

**Tests.**
- `tests/strict/ts_terminates.ts` passes `--strict`, with termination "proved" (stated) for all 9 functions:
  - `countdown` (no invariant needed: the measure is the variable itself);
  - `indexOf` over `data.length`;
  - `countdownFloor` over a `number` that need not be an integer (`Math.floor(n)`, finite by its invariant);
  - `meet`, whose measure is non-negative only by its invariant;
  - `lex`, a lexicographic pair;
  - `skipZeros`, a `do … while`;
  - `sumTo`, recursion;
  - `isEven`/`isOdd`, mutual recursion.
- `tests/strict/ts_terminates_fails.ts` fails with exactly 7 named failures, each refuted with an input the interpreter replays:
  - `noProgress`: the measure does not decrease, and the loop never ends past 64 bytes;
  - `offByOne`: the measure is -1 when the last iteration starts;
  - `halfSteps`: a fractional step (`i -= 0.5`);
  - `infiniteBound`: `n = Infinity`;
  - `nanBound`: `n = NaN`, with `!(i <= 0)`;
  - `halved`: the measure `i * 0.5` is not an integer;
  - `down`: recursion on a non-integer.
- `tests/soundness/ts_measures.ts`:
  - `rounding`, past 2^53: not proved;
  - `halfSteps`, from an exact integer: not proved;
  - `exactSteps`, the same shape within 2^53: proved.
- `tests/reject/ts_decreases_type.ts` (boolean, element read) and `tests/reject/ts_decreases_syntax.ts` (unparsable, empty, twice on a loop, twice on a function, late), both `ZT0401`, and `tests/reject/default_param_decreases.ts` (`ZT0101`), also agree with `zoni analyze`.
- `strict_builds` asserts the evidence, the 7 failures, that `zoni core --lower` carries no measure (clones included), and that `zoni run --contracts` traps on `rounding` with three bytes and not on `exactSteps`.
- `zoni diff --native`: 1,049 cases for `ts_terminates.ts`, 503 for `ts_terminates_fails.ts` and 600 for `ts_measures.ts`, with no mismatch across Node, Core, lowered Core and C. Functions that run forever on some inputs (in JavaScript too) get `// @numbers` inputs on which they end. Recursive ones leave out depths between Zoni's call-depth limit (2,000) and Node's stack: before that, `isOdd(65535)` returned `true` in Node and trapped in Zoni. That is the existing resource-exhaustion boundary, not a measure.

**Defects found** (older than E32, both in the contract directives, each with a regression test):
- `"requires"` or `"ensures"` without a clause crashed the frontend: the clause's offset was taken from an empty string outside the file, and padding the clause to it overflowed (`capacity overflow`). It is now `ZT0401`, "cannot parse the `requires` clause" (`tests/reject/contract_empty_clause.ts`).
- A tab after `requires` or `ensures` slipped past the rule that rejects clauses on a function with a default parameter: the rule looked for the word and a space, while the clause reader splits on any whitespace. Both now read the first word (`tests/reject/default_param_decreases.ts`).

**Gaps found.**
- *Mixed measures are slow.* Converting a loop-head shadow to `Float64` (`(_ to_fp 11 53) RNE (to_real i)`) is where Z3 spends its budget, e.g. `i += 0.5` from `let i = 0`, or `i < n` with `n: number` and `let i = 0`. One such obligation timed out at 50 s; written with `int2bv` it took 26 s. The fails file uses `number` loop variables throughout (`let i = n`) so that every obligation is decided. The conversion is shared by every proof and was not changed here. A mixed measure comes back unknown, never proved.
- *The proof does not know that `i` only grows*, so `data.length - i` needs `"invariant i >= 0"`: at the head `i` could be -2^53, where the double rounds. Inferring such facts from number lowering's ranges would remove most of these invariants.
- *All-or-nothing reliance.* A measured function's every contract-kind obligation must be proved (E29). An accumulator whose exactness is not proved (`s += data[i]` without an invariant) therefore blocks termination, even when the measure does not read it. That is conservative, not unsound.

**Open.**
- Implicit or inferred measures for counting loops, with the obligations above.
- A faster exact-integer to `Float64` conversion in the encoding.
- `f64` measures in `.zn`, now that Core has them.
- The JSON validator (E30) could now state measures for its loops.

**Independent adversarial review (the fifteenth).** No false termination proof, and the verdict was to ship after the fixes below. Each has a regression test in `tests/soundness/ts_measure_calls.ts` or `tests/soundness/measure_calls.zn`, run by `soundness_regressions` and `measure_calls` (`cli/tests/conformance.rs`), and each test fails on da2c638, the first version of this entry:

| Finding | Fix |
| --- | --- |
| **Measures ran without `--contracts`.** The interpreter evaluated a loop's measure at every back edge even when it checked nothing: the back edge paired the reading before, which was `None`, with a fresh reading after. A measure is a claim that JavaScript never evaluates, yet a slow measure made `zoni run` slow, and one that called a function that never returns made it hang (`h` in the repro: at da2c638, `zoni run` ends with "step limit exceeded" instead of `0`) | The measure after is evaluated only when the one before was, and that is only under `--contracts`. Function entry, recursive calls, invariants and `ensures` were already evaluated only under `--contracts`. `h` returns `0` at once without `--contracts` |
| **A measure that calls a function of its own cycle overflowed the native stack.** Evaluating the measure called the function, whose recursive call checked the measure again, without end and below the call-depth limit, since a call's measure is checked before the call enters `call_full`, where the depth is counted: `zoni prove` (its counterexample replay), `zoni run --contracts` and `zoni build --strict` aborted on `decreases r3(n)`, in TypeScript and `.zn` | A call made while a contract clause or a measure is evaluated checks no measure, neither a recursive call's nor a loop's (`clause_depth` in the interpreter, as the prover's `contract_depth`): it is not a call of the program. `cycleMeasure` and `r3` now trap with "termination measure did not decrease" (their measure is 0 everywhere), and the prover refutes it; `isEven`, whose measure mentions `isOdd`, runs and is proved |
| **The same check gave false traps from `ensures`.** A call in an `ensures` to a function of the same cycle on the same argument (`ensures result !== oddEnsures(n)`) was checked as a recursive call, and "termination measure did not decrease" was reported for a correct function | Covered by the previous fix: `evenEnsures(12)` returns `true` under `--contracts` |
| **Every failure in a measure was swallowed.** Running out of steps or call depth while evaluating a measure (or a callee's `requires`, when checking a recursive call) skipped the check, as an ill-defined measure does, so the outcome could not be told apart from a measure that held | Resource exhaustion is the run's trap, with its own message: `deepMeasure` reports "call depth limit exceeded in `deep`" under `--contracts`. Other failures still skip the check (any total reading is a valid measure) |
| **An `ensures` that calls its own function overflowed the native stack** (found while fixing the above). `ensures result === selfEnsures(n)` nests without end, and the call depth was decremented before the `ensures` ran, so the limit never stopped it. At da2c638 the measure check stopped it first, with a false "did not decrease" | The call depth covers the callee's `requires` and `ensures` (`call_full`); a failing `requires` no longer leaks a level. `selfEnsures(5)` reports "call depth limit exceeded" |
| **Wording.** (a) "Termination proved" did not say for which calls: `countdownFloor` is proved, and `countdownFloor(Infinity)` runs forever, as in Node. (b) TYPESCRIPT_SUBSET.md said the compiled code never evaluates measures, without saying what the interpreter does. (c) The soundness argument said an opaque callee in a measure has "the same" value at both readings, which is false when its arguments differ | (a) The evidence's termination entry has `means`: "every call that meets the function's `requires` finishes (returns or traps) rather than running forever" (asserted in `strict_builds`), and TRUST.md, SPEC.md and TYPESCRIPT_SUBSET.md say the same. (b) TYPESCRIPT_SUBSET.md and SPEC.md say measures are evaluated only under `--contracts` and never in a call a clause makes. (c) The argument now rests on the obligations holding for every value of the call, independently at each reading |

**Merged with E34** (2026-12-26). A measure after an inlined call is now checked under the condition that the call returned, so it can be proved because the callee never returns. That does not make the function terminate: a strict build requires every function it can reach to terminate. `tests/soundness/ts_measures_after_calls.ts` and `measures_after_calls_that_never_return` check both, and a measure that decreases through an inlined call. `soundness_regressions` started every file at once, and slow proofs ran out of wall-clock time on a busy machine (`isEven` in `ts_measure_calls.ts`). It now runs three files at a time, and asks again, with a longer limit, for an expectation missed with an "unknown". Compared with main 4a2a4c8 on 173 files: no trap proof was lost, and the only obligations that went are lowered code's termination measures, which `lower_numbers` drops because termination is proved on the source.

## 2026-12-21 · E33: zoni.toml, private build directories, and an app that imports the addon

**Hypothesis.** A TypeScript application can adopt a Zoni addon with one project file and one `require`, keep its pure TypeScript as a fallback that gives the same answers, and get a measurable speedup, without the build touching any file the user wrote.

**Defects confirmed, and fixed** (each has a regression test that fails before the fix):
- *Intermediates clobbered user files.* `zoni build` wrote the generated source next to the output and deleted it afterwards: `foo.c` for the C backend, for executables and addons alike (E28 noted the addon case), `foo.rs` for `--backend rust`, and `foo.rt` (kept) plus `foo.bodies`, `foo.object` and `foo.link` for `--backend rattle`. A user's file of any of those names was overwritten and then deleted.
- *A failed strict build deleted `foo.c`* whether or not this build wrote one (`--strict` without `--emit-c` on `tests/strict/fails.zn` next to a user's `foo.c`).
- *The output could be the source.* `zoni build foo.ts -o foo.ts` replaced the TypeScript with the executable.
- *Counterexample replay clamped slice elements to 0..255* whatever the element type. A failure that needs a negative or large `i32`/`u32` element was replayed on a clamped value, did not fail, and was reported UNPROVED ("the proof needs more facts") instead of REFUTED. Such slices also printed as `hex:` of 128-bit two's complement (`-1` as 32 `f`s). Reports only: a refutation is reported only after the interpreter reproduces it, so the clamp could hide a real counterexample but never invent one.

Other paths were checked and write nothing next to their outputs: `zoni diff` and `zoni analyze --build` work in their own temporary directories, a proved Rattle build works in the shared module under `~/.cache/zoni/rattle-proved` and copies the binary out, and the addon's `.d.ts` was already protected (E28).

**Built.**
- *Private build directories* (`cli/src/main.rs`). Every intermediate goes to a fresh directory under `TMPDIR`, created with mode 0700 by `create` (never reused), and removed when the build ends, on failure too. The intermediate is always named `zoni_native.{c,rs,rt}`: Clang records the source's file name in the symbol table and rustc records it in panic locations, so a name taken from the output made the bytes depend on it. rustc and the Rattle steps run in that directory on relative names. `--emit-c` still writes the source next to the output (now also `.rs` and `.rt`), but replaces an existing file only if it begins with zoni's `Generated by zoni from` line, and otherwise fails before writing anything, as the `.d.ts` check does. A failed strict build removes only what it wrote. The source, the output, the evidence, the `.d.ts` and the emitted source must be different files (after the review, D1–D3 below: compared as normalized absolute paths and by device and inode). Change of behavior: `--backend rattle` no longer leaves `foo.rt` next to the output unless `--emit-c` is given.
- *`zoni.toml`* (`cli/src/project.rs`, docs/PROJECT.md, `zoni build --help`). `zoni build` with no FILE reads the nearest `zoni.toml` in the current directory or a parent and builds each `[[build]]` table in order. Keys: `source` and `output` (required, relative to the file), `name`, `target`, `backend`, `strict`, `proved`, `evidence`, `trap_proofs`, `cc`, `opt`. Parsing is `serde` with `deny_unknown_fields` over the `toml` 0.8 crate (newly added, with `serde`), so an unknown key at any level, a wrong type, or an unknown target or backend is an error with its line and column. Consistency (`target = "node"` needs `backend = "c"`, `proved` needs `rattle`, unique names and outputs, no empty strings) is checked before anything is built. Command-line flags override the file. A flag that would drop a guarantee the file requests (`--no-strict`, new, against `strict = true`; any `--backend` but `rattle` against `proved = true`) fails before any build unless `--allow-weaker` is given, and then each dropped guarantee is printed as a warning. `--name` selects one build; `-o` and `--evidence` need one. `zoni build FILE` ignores `zoni.toml`, and `--name`, `--no-strict` and `--allow-weaker` are refused with FILE. There is no `verified` key or flag: the guarantee-bearing settings are `strict` and `proved`, and `verified = true` is rejected as an unknown key.
- *`examples/addon-app`*: a Node 26 and Bun app in TypeScript, run directly (`node app.ts`). `zoni.toml` builds the addon `build/json.node` (strict, with evidence) and the executable `build/json` (strict) from `examples/json/json.ts`. `validator.ts` loads the addon with `createRequire` if it is there, and otherwise imports `json.ts` itself (`ZONI_ENGINE=native|typescript` forces one). `app.ts FILE...` prints validity and depth per file. `compare.ts` runs the addon and the TypeScript on every case of `examples/json/corpus.tsv` and on given files, and checks each answer against the other and the corpus's expected one. `bench.ts` is the benchmark below. The README has the exact commands.
- *Tests.* `project::tests` (4 unit tests: defaults, every rejection, override and weakening rules, discovery). In `cli/tests/conformance.rs`: `build_keeps_user_files` (user's `foo.c`, `foo.rs`, `foo.rt`, `foo.bodies`, `foo.object`, `foo.link` survive exe, addon, `--no-trap-proofs`, rust and rattle builds and a failed strict build; `--emit-c` refuses them; the source is never the output; `TMPDIR` is empty afterwards); `builds_are_deterministic`; `project_file_rules` (CLI errors for unknown keys, wrong types, weakening flags, `--name`, `-o`/`--evidence` with two builds; `--allow-weaker` warns; paths resolve from the file's directory when run two levels down; a strict build's evidence says `strict: true` with `-o` and `--evidence` overridden); `addon_app` (below); `tests/soundness/replay_element_range.zn` (an `i32` element that must be negative and a `u32` one that must be at least 1000 are now REFUTED, with `xs = [-1]` and `xs = [1000]`; a `u8` case still is).

**Results.**
- *The demo.* `addon_app` copies the app and `examples/json` to a temporary directory and runs `zoni build`, without FILE, from `samples/`. Both builds pass strict. Under Node 26.8.2 and Bun 1.3.3, `compare.ts` checks 9,578 cases (the 9,562 of the corpus, 883 of them valid texts, plus both functions on the 8 sample files): the addon and the TypeScript agree on every one, and on the corpus cases both match its expected column. That column is what `examples/json/corpus.mjs` computed with `JSON.parse` behind a fatal `TextDecoder`, rejecting texts nested deeper than 256 itself (E30); it is not a run of `JSON.parse` in this test. `app.ts` prints the same lines with either engine, and the executable from the same `zoni.toml` agrees on a sample. With the addon moved away, the app falls back to the TypeScript with the same output, and `ZONI_ENGINE=native` and `compare.ts` fail with "no addon at ...".
- *Deterministic builds: they hold.* Building `examples/json/json.ts` twice, once from the repository root with a relative source path into `a/first` and once from another directory with the absolute path into `b/c/second`, gives byte-identical executables and addons. The rust backend (on `examples/binary/sniff.ts`) does too. The addons' `.d.ts` files differ only in their first line, which names the source path as given. What makes it hold: the fixed intermediate name, no debug information, a build ID that is a hash of the contents, and trap proofs under a fixed Z3 resource budget (10M per query) rather than a timeout (E23), so which checks are omitted does not depend on load, as long as no query reaches the 30 s wall-clock backstop first. Under heavy load one can, and then that function keeps its checks and the bytes differ (the build says which functions had their checks omitted). Not claimed: across Clang, rustc, Z3 or zoni versions, or for the Rattle backends (Bazel and Rattle's own outputs were not checked). On main before this change, two builds into outputs of the same file name were already identical; different output names gave different bytes (`json.c` against `json2.c` in the symbol table), and rust builds embedded the full `.rs` path.
- *Speed* (`bench.ts`; inputs from a fixed seed, with SHA-256 prefixes `9ce434047427a359`, `7056d63a0483c151`, `4553614793936dc2`, the same under Node and Bun; one warm-up run, then the median of 7). Shared 12-thread i7-10750H at load average 12–18, so ratios only. Median MB/s:

  | Workload | Node: addon | TypeScript | addon / TS | Bun: addon | TypeScript | addon / TS |
  | --- | ---: | ---: | ---: | ---: | ---: | ---: |
  | 100,000 log lines of about 160 B | 306 | 380 | 0.80× | 193 | 398 | 0.49× |
  | 1,000 API responses, 81.7 MB | 487 | 229 | 2.13× | 343 | 359 | 0.96× |
  | one 17.0 MB file | 294 | 182 | 1.62× | 310 | 202 | 1.53× |

  A second Node run gave 0.78×, 1.74× and 1.55×. An earlier trial at a quarter of the sizes and 3 runs, at load 20, had the addon at 0.24× on the log lines: small-document figures vary the most. So the addon is about 1.5× faster on a large file under both hosts and about 2× faster on the API responses under Node, but not under Bun, and it is slower than the JIT on small documents. A microbenchmark (not committed) put a call on one 135-byte buffer at 0.8 µs in Node and 1.6–1.9 µs in Bun under this load, of which validating the bytes is perhaps 0.3 µs. E28 measured 153 ns (Node) and 273 ns (Bun) per call on a 10-byte buffer at load 2.7. `JSON.parse` behind a fatal `TextDecoder` (it builds values and has no depth limit) ran at 21–73 MB/s, for context.
- *Full suite* (after the review fixes). `cargo test --release --no-fail-fast` at load average 12–17, with Node 26.8.2, Bun 1.3.3, Clang, rustc, Z3 5.5.0, ZONI_RATTLE and ZONI_BAZEL set (`tsc` is not installed, so declarations are parsed by Bun): 63 tests passed, 0 failed, 0 ignored. That is `zoni`'s 5 unit tests (`project` 4, `paths` 1), `analyze` 6, `conformance` 32 (1,585 s, most of it `every_engine_agrees` with proved Rattle builds), `zoni-codegen` 8, `zoni-interp` 4, `zoni-prove` 4, `zoni-ts` 2, `zoni-backend-c` 1 and `zoni-core` 1. Before the review fixes it was 55 of 55.

**Open.**
- *Small calls lose.* The addon's per-call cost (Node-API call, argument checks, the buffer's backing store, the arena) is larger than validating a 160-byte document. A batch entry point (many documents per call) or offsets into one buffer would amortize it. Where the time goes per call was not profiled.
- *`zoni.toml` is minimal on purpose.* No `lower` key (`--no-lower` is a debugging flag), no defaults shared across builds, no `--project PATH`, no globs, and `zoni diff`, `prove` and `verify` do not read it. `zoni build FILE` ignores a `zoni.toml` even if it lists FILE with `strict = true`; that is documented, not warned about. `trap_proofs = false` has no flag that turns proofs back on, which is intended (it only keeps more checks).
- *Emitted sources are protected by their first line.* A user file that happens to begin with `/* Generated by zoni from ` or `// Generated by zoni from ` is treated as zoni's and replaced by `--emit-c`. The same holds for the `.d.ts` (E28).
- Replay only decides between REFUTED and UNPROVED, after the solver found a model, so the clamp fix cannot turn an unproved obligation into a proved one.
- The Rust and Rattle executables still do not read `@file` arguments (E30).

**Independent adversarial review.** The verdict on 7b5b74f was to ship after fixes. Seven defects, each with a reproduction, and five further points. Each has a regression test in `cli/tests/conformance.rs`, checked to fail against the 7b5b74f binary (`ZONI_TEST_BIN=<old zoni> cargo test --test conformance -- <name>`: all seven fail) and to pass after the fix:

| Finding | Fix |
| --- | --- |
| **D1. The evidence could overwrite the output, and a strict build still passed.** `zoni build p.zn -o out --evidence ./out --strict` exited 0 and left `out` as JSON, also from `zoni.toml` (`output = "build/p"`, `evidence = "./build/p"`). The check canonicalized paths, which fails for an output that does not exist yet, and then compared raw text | Paths are compared as normalized absolute paths (the existing parent canonicalized, `.` and `..` resolved) and, once both exist, by device and inode (`cli/src/paths.rs`). Every pair of source, output, evidence, `.d.ts` and emitted source is checked before anything is built. `evidence_is_neither_output_nor_source` |
| **D2. Evidence written to a hard link of the source destroyed the source** (`ln q.zn hl.zn; zoni build q.zn -o o7 --evidence hl.zn`) | The device-and-inode comparison refuses it. The evidence is written to a new file in the same directory and renamed over the path, so even a link that passed would be replaced, not written through. `-o` as a hard link of the source is refused for every backend, Rattle included. Same test, which also checks that evidence at a symlink leaves the file it pointed at alone |
| **D3. `--emit-c` could overwrite the output**: `-o prog.c --emit-c` left `prog.c` as C source, and `--backend rust -o x.rs --emit-c` likewise | The emitted path takes part in the same pairwise check. `emitted_source_is_not_the_output` |
| **D4. In `zoni.toml`, a non-strict build could replace a strict build's output**: uniqueness compared raw joined paths, so `output = "b/p"` (strict) and `output = "./b/p"` (loose) both built and the loose one won. One build's evidence was not checked against another's output | Every path in the project is normalized, and all outputs, evidence files and `.d.ts` files of all builds (and with `--emit-c` the emitted sources) must be pairwise different files and different from every source, checked when the file is read and again for the selected builds after flags are applied. `project_builds_write_distinct_files` |
| **D5. `--proved` without the Rattle backend was silently dropped**: `zoni build p.zn --proved --strict` exited 0 with a C build, and so did a project build with no backend | An error in both modes. No existing test, benchmark script or `demo.sh` relied on the old behavior (each passes `--backend rattle` with `--proved`). `proved_needs_the_rattle_backend` |
| **D6. An interrupted build left `$TMPDIR/zoni-build-*` behind** (SIGINT during the C compiler) | Cleanup on SIGINT, SIGTERM and SIGHUP (`cli/src/scratch.rs`). `ctrlc` is not in Cargo.lock, so it is a minimal handler: build directories are registered (as leaked C strings) before they are created; the handler unlinks the six fixed intermediate names in each and removes it, restores the default action and re-raises the signal, so the exit status is still the signal's. It calls only `unlink`, `rmdir`, `signal` and `raise`. A signal ignored at start stays ignored. SIGKILL still leaves the directory. `interrupted_build_removes_its_directory` (a slow fake `--cc`, then SIGINT and SIGTERM) |
| **D7. `--emit-c` wrote through symlinks**: an `out.c` symlink to a file starting with zoni's header was overwritten at its target, and a failed `--strict --emit-c` build deleted the user's `out.c` symlink | A symlink at an emitted path, or at the `.d.ts`, is refused before anything is written; generated files are written by rename, never through the path; a failed strict build removes the output and only the generated files this build recorded writing. `emit_c_does_not_follow_symlinks` |
| **The `zoni.toml` search walked to `/`**, and `cc` is a key, so a `zoni.toml` in a shared parent directory could run any command | The search stops after the first directory that holds `.git`, or at `$HOME`. A candidate not owned by the current user (or a symlink to one) is an error. The file used is always printed (`using ../zoni.toml`). `project_search_and_build_flags`, and `project::tests` |
| **`zoni build FILE` silently ignored a `zoni.toml` that builds FILE strictly** | A warning names the project file, the build and the guarantees it asks for. Same test |
| **`--emit-c` with a proved Rattle build did nothing** | An error that says where the proved crate is. Same test |
| **`cc` and `opt` were not in the evidence, and `opt` could redefine runtime guards** (`-DZN_MAX_DEPTH=...`) | The evidence records both (for the C backend). `--opt` and `opt` accept only `-O0`, `-O1`, `-O2`, `-O3`, `-Os`, `-Oz` and `-Og`; `-Ofast` is refused too, since fast-math breaks JavaScript number semantics. `cc` is documented as trusted (docs/PROJECT.md). Same test |
| **Doc claims.** Determinism was stated without the 30 s wall-clock backstop; "match `JSON.parse`" overstated what `addon_app` compares; "the evidence may be neither" was not true before D1 and D2 | Corrected above and in docs/PROJECT.md |
| **`addon_app` could pass without Bun or Z3 and say nothing visible** | A missing tool prints `NOT CHECKED (<tool> is not installed): <what>` straight to standard error, which the test harness does not capture, and `ZONI_REQUIRE_ALL=1` turns any missing tool into a failure |

**Docs updated at merge.** STATE.md (WS5, backlog) and STATUS.md.

## 2026-12-21 · E34: The caller's code after an inlined call is conditioned on the callee having returned

**Problem.** E31 left the helper validator's `scan` and `scanKey` with open obligations. In `i = skipWs(data, i); … data[i]`, the prover inlined `skipWs`, but the caller's code after the call was checked under the reach condition of the call itself. That includes the paths on which the callee loops forever, so nothing tied `i` to a return of `skipWs`. The facts its loop exit gives (`i >= start`, `i >= 0`, `i <= data.length`) hold only where it returned, and so never reached the caller. `scanKey` was 139/143 and `scan` 800/827 on `zoni prove --lowered`.

**The choice.** E31 named two remedies:
- (a) Check the caller's code after an inlined call under the callee's *return condition*: the disjunction of the reach conditions of its return points.
- (b) State each integer return range that number lowering computes as an `ensures` of the lowered function, which callers would assume and which would be proved.

(a) is taken. Its only new premise is operational: in Core, the interpreter and the compiled code, the statement after a call runs only after the call returned at one of its `return` statements. Everything it adds to a caller's proof is already part of the encoding, namely the callee's own path conditions, which are the same over-approximation of the callee's executions that the callee's own obligations already rest on. Nothing is derived from the lowering's analysis, and nothing is assumed that is not also an obligation of the same proof. (b) would add a statement from the lowering's analysis that becomes a fact for callers, so a caller's trap proof would rest on a second proof (the callee's `ensures`) plus the rules for when assumed contracts count as established (`assumed`, E23). It would make every such callee modular, which loses what inlining knows (exact results, relations between results and arguments, the in-out values). For a callee that never returns its `ensures` is vacuously true, so (b) gets the same "nothing after the call" as (a), but through a contract that is assumed rather than through the callee's actual paths. And it would put new clauses in front of Rattle. (a) is also more general: it works for every inlined callee, with or without number lowering, and for facts no range states (`k <= 10` from `while x > 10 {}`).

**Built** (`compiler/prove/src/lib.rs`).
- `Cx::returned` holds the return condition of the calls evaluated so far in the current statement, `"true"` when there is none. Every obligation is checked under `reach ∧ returned` (`ob`). When the statement's expressions are done, the statement's continuation is `reach ∧ returned`, and `returned` is reset (`take_returned`: assignments, expression statements, `return`, the condition of an `if`, and a loop's condition, whose calls the body and the exit both follow).
- `call` checks the call under `reach ∧ returned`, and resets `returned` while the callee's own code is followed, so the callee's statements track their own calls. Afterwards `returned` is what it was, and, for an inlined call outside contract clauses, also the callee's return condition (`inline` now returns it).
- A modular call to a callee with an `ensures` adds a fresh condition, the only one under which that `ensures` is assumed (see the review below).
- Nothing is added for a call that is not followed and has no `ensures` (recursion, past the inlining depth), and for any call in a contract clause, invariant or measure (`contract_depth > 0`, E29's rule is unchanged).
- A branch adds only under its own condition. For `c ? a : b`, `returned` becomes `ite(c, returned_a, returned_b)`. For `x && y` it is `ite(x, returned_y, returned_before)`, and for `x || y` the mirror image.
- A callee with no reachable return point has return condition `false`, so the rest of the caller is unreachable. Its arguments, and everything before the call, are checked as before.
- A non-unit callee's normal exit (end of body without `return`) still counts as a return, with a fresh value of the result type. Core rejects such a function (ZC0002), so the path is never taken. The encoding's condition for it is false as well: a body that ends in `while true` without `break` exits under `head ∧ ¬true`. But the return condition must not depend on the Core check: before, the path was simply dropped (E23), which was harmless because nothing was conditioned on it.
- `and` folds `false`, as `or`, `not` and `merge` already did. Without it, the exit of a `while (true)` had the reach `(and head false)`, which `inline` did not recognize as dead. It joined the fresh value with the callee's real results, so an exact-integer result became a `Float64`, and `jsonDepth`'s `ensures` (`examples/json/json.ts`), proved on main, was "unknown": `zoni build --strict` failed on the JSON demo. The first version of this entry compared only trap proofs, which this did not affect. `json_demo_is_strict` now builds the demo strictly.
- A statement that begins with `returned` other than `"true"` marks the proof unsupported (an internal consistency check).

**Why it is sound.** Claim: for every concrete execution that reaches a program point, there is an assignment of the encoding's symbols under which that point's reach (and now `returned`) holds and every value is the execution's value there. That is the property the whole encoding already rests on, for every obligation and every inlined callee. The change adds a conjunct `returned` to points after inlined calls. So it is enough that `returned` holds on each such concrete execution:
- A concrete execution reaches the statement after `x = f(a)` only if `f` returned, and then it returned at some `return` statement `r` (or at the end of a unit body), under that same assignment. By the claim applied to `f`'s inlined body, `r`'s reach holds, so the disjunction does. A trap or a loop that never ends reaches no `return`, and no continuation.
- The encoding evaluates operands in Core's order (arguments, then the call; left operand, then right), the same order as the interpreter and the C backend (`ordered`). So "the calls before this point" is the same set in every engine.
- Where a call is not evaluated, it adds nothing. A `?:` branch, or the right side of `&&` or `||`, is conditioned as described. Intrinsics evaluate every argument, in the interpreter and in C. A call in a clause is never executed, so nothing follows from its returning, and E29's reasoning stands: such calls follow only loop-free, non-recursive callee code, and their return condition is ignored.
- Loops in the callee are already over-approximated: the loop's variables are havocked at the head, its invariants assumed there, and the exit is the head with the condition false. Those invariants are obligations of the caller's own proof (inlined from the callee), so a caller whose proof is complete has proved them. A caller's trap proof is used only when every obligation is proved (E23), and that rule is unchanged.
- A trap inside the callee is not assumed away. It stays an obligation of the caller, checked under the call's reach, not under the callee's return condition. A path through a trap still reaches the callee's return points in the encoding, so the return condition does not exclude it.
- Recursion and the inlining depth: the call's result is a fresh value, and `returned` is unchanged.
- Modular calls: the result is a fresh value, and the callee's `ensures` is asserted as `pre ∧ r ⇒ ensures`, where `pre` is the call's reach with the callee's `requires`, and `r` is a fresh Boolean conjoined to `returned`. In an execution where the call returned, take `r` true: the `ensures` holds, since it is proved for every call that returns. In one where it did not, take `r` false: the assertion says nothing, and no point after the call is reached. So the claim holds for every execution, including at points before the call.

What each kind of claim then means:
- *Trap freedom and check omission.* A check proved unreachable because a callee never returns on the inputs that would reach it is a check no execution reaches. The compiled code must not return from that callee either. The C backend emits every Core loop as `for (;;) { if (!(c)) break; … }`. Its controlling expression is a constant, so C11's licence to assume that a loop terminates (6.8.5p6) does not apply, and Clang keeps the loop. An unbounded recursion stops at the call-depth check, which is always kept. `inline_return_condition` builds `after_spin`, whose read is proved in bounds only through `spin_big`'s return condition. The test runs it on an input where `spin_big` loops, and the program is still running when it is stopped after 2 s. It does not read out of bounds. TRUST.md says so in the C backend row.
- *Partial correctness.* An `ensures` is about executions that return, and those passed through every call's return.
- *Termination.* A loop measure in the caller may now be proved only on paths where an earlier callee returned. That is enough: a function terminates only if every function it can reach terminates (`strict::terminates`, E29), so a call that does not return already fails the caller's termination through the callee.

**Not done: accepting a caller's proved `requires` obligations when it fails elsewhere** (E31, "Open"). The finer rule would let a callee with a `requires` keep its trap proof when its callers prove the `requires` at their calls but fail on unrelated obligations. It does not fall out cleanly:
- The sound version must still require every obligation the `requires` proof may rest on: invariants (including those inlined from callees, which the return condition now relies on), callee contracts, and the `Exact` obligations, which are preconditions of the encoding itself (a value the encoding tracks as an exact integer must be one). After this entry, `scan` fails only on three `Exact` obligations (below), so the rule would not change the helper validator.
- Builds stop each proof at its first unproved obligation (`stop_at_failure`). So the rule would need a second solving pass over failing callers, restricted to the obligation kinds it trusts.

**Tests.**
- `tests/soundness/inline_returned.zn`: 12 expectations. Each `refuted` one is a program where a plausible wrong version of this change proves a reachable trap unreachable:
  - the earlier read for `n > 10` (`before_spin`, `cond_call`);
  - a trap inside a callee that then never returns (`inside_spin`);
  - an argument evaluated before a callee with no return point (`arg_before_never`);
  - `or` and `and` that skip the call (`skipped_or`, `skipped_and`);
  - a callee's loop exit read over its entry values (`havoc_exit`);
  - a call past the inlining depth (`past_depth`);
  - a recursive call (`after_recursion`);
  - a trap in a callee that otherwise returns (`trap_callee`).

  `after_spin` and `taken_and` must be proved.
- `tests/soundness/ts_inline_returned.ts`: the same for `?:` (both branches) and `||` in TypeScript, as `ensures` (TypeScript element reads do not trap). `takenTernary` must be proved.
- **Deliberately broken variants.** Each was built in a separate target directory and run against these files and `contract_call_vacuity.zn`. Each one wrongly proves the functions listed. With this entry's version, every expectation holds. On main, nothing in these files is wrongly proved, and the three `proved` expectations fail, since they need this entry. `skipped_or` and `skipped_and` are only "unproved" on main: its counterexample can take the path where `spin_big` loops, which the replay does not reproduce.

| Variant | Wrongly proved |
| --- | --- |
| A: assume `reach ⇒ returned` globally at the call, instead of conditioning what follows | `before_spin`, `inside_spin`, `arg_before_never`, `cond_call` |
| B: a branch's calls count unconditionally (no `ite` for `?:`, `&&`, `||`) | `skipped_or`, `skipped_and`, `skippedTernary`, `skippedElse`, `skippedOr` |
| C: a call that is not followed (depth, recursion) counts as having no return point | `past_depth`, `after_recursion` (every obligation after the call vanished) |
| F: calls in clauses follow loops and use their return condition (E29 undone) | `spin`, `spin2`, `spin3` of `contract_call_vacuity.zn` |

  `havoc_exit` and `trap_callee` guard designs other than these (computing a loop's exit from its entry values; taking a callee's trap conditions as facts). Each is refuted.
- `cli/tests/conformance.rs` `inline_return_condition`: builds `inline_returned.zn`. `after_spin` and `taken_and` are compiled without checks, and the other ten keep theirs. It runs `after_spin` on a returning input, runs both proved functions on inputs where the callee loops (stopped after 2 s with exit code 124, never an out-of-bounds read), and runs four of the others on inputs that trap ("index out of bounds"). It also checks that `scanKey` is fully proved on the lowered helper validator.
- `rattle_proves_contracts` (E31, review 14) asserted that `classAfterSpaces` in `tests/rattle/ts_ranges.ts` was "partly proved", because only the analysis knew its index's range. Z3 now proves that range at the call in `anyHighWord`, through `skip`'s loop exit, so the contract is "proved" there, and the test says so. To keep what that test checked (a range only the analysis knows is never counted as established), the fixture gains `skipStated`, `classAfterStated` and `anyHighStated`. `skipStated` has an `ensures` that says nothing, so its calls are modular, and Z3 cannot know that its results are at least 0, while the analysis does. The strict build now fails with two guarantees not established (`classAfterStated`, and `skipStated`, whose own range comes from the same caller), naming `anyHighStated`. The functions already in the file lower exactly as before.

**Results.**
- Helper validator (`zoni prove --lowered bench/params/helpers.ts`): `scanKey` 143/143 (before 139/143). `scan` 824/827 (before 800/827). Its loop-entry invariant, the bounds and conversions after each helper call, and every `requires` of `scanKey`, `scanString`, `scanNumber` and `skipWs` at its calls are proved. Three obligations are left, and none involves a call: `values++` and `depth--` (unproved) and `depth++` (unknown) must stay exact integers. `depth`, `deepest` and `values` are `f64` counters, which number lowering does not bound, so the prover's loop head allows them up to 2^53. The other helpers were already proved.
- `tests/conformance/ts_param_facts.ts` (`--lowered`): the loop-entry invariants of `words` and `wordsBack` are now proved. Each keeps one `Exact` obligation about an `f64` counter. Nothing else changed, and nothing is refuted except `h`'s overflow, as before. Some functions have more obligations than before (`spaces` 35 → 39, `drift` 44 → 48). Obligations that were duplicates under one reach condition now fall under different return conditions, so they are no longer merged.
- **Trap proofs.** Built every program in `tests/conformance`, `examples`, `bench`, `tests/rattle`, `tests/soundness`, `tests/strict`, `tests/diff` and `tests/addon` (77 files) with main 6b575b7 and with this change, and compared the functions each build reports as "Z3 proved the lowered code free of traps":
  - Newly trap-free: `skip`, `classAfterSpaces` and `anyHighWord` in `tests/rattle/ts_ranges.ts`. These are the three that lost their omitted checks in E31, and they get them back. `after_spin` and `taken_and` in the new soundness file are also newly trap-free.
  - No function lost its proof.
  - The helper validator's set is unchanged (`isHex`, `isDigit`). `scan` is not fully proved, and its helpers have a `requires`, so they qualify only if `scan` does.
  - Two files fail to build with either binary, as before: `bench/json/bench-tail.ts` and `tests/diff/optional_rejected.ts`, the latter by design.
- **Fuzzing.** Two generators, run outside the repository. One writes random `.zn` programs whose callers depend on callees that loop forever above a threshold, trap above one, return shifted values, recurse, sit behind call chains three to seven deep (past the inlining depth), have no return point, or are called from `or`/`and` operands, `if` and loop conditions and unit statements. The other writes TypeScript in the helper validator's style: position helpers (skip, find, step back, clamp, step, nested) whose results feed reads and loops in exported callers. Each program is built three ways: with trap proofs; with trap proofs and every `__builtin_unreachable()` replaced by a call that prints a marker and exits; and with `--no-trap-proofs`. Every export then runs on adversarial inputs, with each run stopped after 0.3 s. A reached omitted check, or any difference from the build that keeps its checks, counts as a failure. Separately, each program is built with main 6b575b7 to see which trap proofs are new.
  - `.zn`: 300 programs and 32,004 runs. 6,274 runs loop, in all three builds alike. The change proves 1,636 functions trap-free, 58 of them newly, and none that main proved is lost. No omitted check was reached, and no output differed.
  - TypeScript: 200 programs and 36,480 runs. The change proves 1,007 functions trap-free, 134 of them newly, and none is lost. No omitted check was reached, and no output differed. The 52 programs with a new proof also ran through `zoni diff --native --rust` (Node, Core, lowered Core, C and rustc): 25,800 cases, no mismatches.
- `zoni diff --native --rust` on `tests/rattle/ts_ranges.ts`, whose `skip`, `classAfterSpaces` and `anyHighWord` are newly compiled without checks: 6,300 cases (three seeds of 700 per export), no mismatches across Node, Core, lowered Core, C and rustc. `inline_returned.zn` is not run through `zoni diff`, which runs all cases in one process, and many of its cases loop by design. `inline_return_condition` and the fuzzing above cover it.

**Benchmark** (`python3 bench/params/run.py main/zoni new/zoni --n 10000 --runs 9`, with "main" built from 6b575b7 in the same target directory before any change). The helper validator's C is byte-identical between the two builds, because the set of functions compiled without checks is unchanged. So no difference is expected, and the two runs show only noise. Load average was 14–17, with other jobs running:

| Run | main median (min–max) | this change median (min–max) |
| --- | --- | --- |
| 1 | 846 ms (719–1725) | 1032 ms (754–1667) |
| 2 | 1002 ms (734–1880) | 1080 ms (654–1590) |

The speedup this entry was meant to unlock needs `scan` to be proved (*Known limits*).

**Known limits.**
- Only inlined calls tell the caller on which inputs they return. A modular call contributes its `ensures` and nothing else, and a recursive call without one, or a call past the inlining depth (4), contributes nothing.
- In clauses nothing changes (E29). A call to a looping function in an invariant is still opaque.
- The return condition is a disjunction over the callee's return points, so a caller that calls many callees in one statement carries one such term per call. No proof in the comparison became slower to the point of failing, but very long call chains in one statement have not been measured.
- The `requires` rule above, and the `f64` counters that keep `scan` from being proved (which would need number lowering to bound `depth` and `values`, or invariants for them), are open. Until then `bench/params` runs with the same checks as before.

**Independent adversarial review (the seventeenth).** The first finding is older than this entry: main 6b575b7 has it. The others were found by a second reviewer in the fix for it (5a19791, 1bc751d), whose verdict was to ship after fixes. About 750 generated `.zn` programs (157,664 runs per build) reached no omitted check and showed no difference, where main reaches an omitted check in 205 of them. A second generator checked "proved" obligations against `zoni run --contracts` on 70 programs and 4,130 runs: none was violated (128 on main). The reviewer then checked the fixes (771b0d4): 90 more `.zn` programs (18,460 runs per build), 25 TypeScript programs (3,200 runs, a small sample with few traps) and 20 programs of the second generator, with no violation. The last correction, a name for every return condition, came out of that check and was not fuzzed.

| Finding | Fix |
| --- | --- |
| **A vacuous `ensures` proved the code before the call, and the executable read out of bounds.** A modular callee's `ensures` was asserted for the whole proof as `pre ⇒ ensures`. That is a fact about the program only if the call returned. For a callee that never returns, `ensures false` is proved vacuously, and the assertion became `¬pre`, a global fact: every obligation under the same reach was "proved", including reads before the call. `zoni build` omitted their checks. In `before_modular` (`let s = xs[n]`, then a call to `never_c` when `n >= xs.len()`), the interpreter traps and the executable segfaulted. The same happened through the callee's `requires` (`before_requires`) and through a function's own `ensures` at its recursive call (`rec_read`) | The `ensures` is assumed only under a fresh condition that the code after the call, and nothing else, is conditioned on (`call_at`). `tests/soundness/modular_returned.zn` has the three programs above, a call skipped by `or`, and two that must stay proved (`after_modular`, `after_small`). `modular_ensures_need_a_return` (`cli/tests/conformance.rs`) builds it and runs each program on a trapping input |
| **The prover panicked when no return is reachable**: a function with an `ensures` whose every `return` follows a call that never returns (`only_dead`). `prove`, `verify` and `build` crashed | Dead returns are dropped before the `ensures` is checked. `tests/soundness/dead_return.zn` |
| **A strict build accepted a contract that can never apply.** The check that a `requires` is satisfiable ran only for functions with obligations, and folding `false` can remove them all. On main this already happened for a body that is only `while true` | The check always runs. `vacuous_contracts_without_obligations`, `tests/strict/vacuous_dead.zn` |
| **Valid proofs were lost, and some took over 100 times longer.** Every obligation after an inlined call mentioned the callee's return condition, and so brought the callee's arithmetic into the query, even for a callee that always returns. This entry's claim that no function lost its proof held only for the programs it compared | Each obligation is tried first without the definitions of return conditions, and with them only if that fails. Leaving out facts can only make a proof fail. The reviewer's example builds in 4.5 s (main 5.8 s, before the fix over 110 s). The first version of this fix missed a callee with one return point after a join or a loop, whose condition already had a name; the reviewer found that too. `return_conditions_are_a_second_try` proves `tests/soundness/inline_hard_callee.zn` (all three shapes) with a small fixed solver budget |

**Comparison after the review fixes** (main 6b575b7 against 2da0e58, all 167 `.ts` and `.zn` files of `tests` except `tests/reject`, `examples` and `bench`, with this entry's new test files).
- *Trap proofs*, from building each file with both: main proves 344 functions trap-free. Lost: `before_modular`, `before_requires` and `rec_read` (the false proofs above), `never_req`, whose only caller is no longer proved, and `dead_after_loop`, whose `requires` can never hold. Gained: the five listed under *Results*. No other difference.
- *Obligations*, from `zoni prove` with and without `--lowered`, stopped after 45 s per file: 801 function results, 763 identical. No function went from proved to not proved except the three false proofs. 23 of the 334 comparisons hit the time limit and were not made (22 with both versions, `bench/sniff/bench.ts` with the new one only, on a loaded machine). Some functions have fewer obligations because `and` now folds `false`. Each that vanished is in dead code: a value returned after a `while true` or after a call that never returns, and an omitted optional argument unwrapped where it is known to be absent (`ts_optional_entry.ts`, `ts_optional_params.ts`).
- The full suite passes, with the Rattle contract test. `every_engine_agrees` compares up to four programs at once and took 301 s instead of 423 s, with other jobs running in both cases.

**Docs updated at merge.** STATE.md (backlog item 1, WS1, WS4) and STATUS.md (SMT proofs row).

## 2026-12-27 · E35: Writing to byte arrays from TypeScript

**Question.** Codecs and hash functions write into a `Uint8Array`. Zoni could only read one. JavaScript gives no promise that two arrays are apart: `f(a, a)` and `f(a, a.subarray(1))` are ordinary calls. Can writes be added without assuming anything about aliasing, in every engine and in the proofs that remove run-time checks?

**Design.**
- *One statement in Core*, `js_store(s, i, v)`: ECMAScript's integer-indexed set on a `&[u8]`. The index may be any number; if it does not name an element nothing happens. It never traps, so it adds no proof obligation. `js_to_uint8` converts the value. Compound assignment and `++`/`--` are lowered by the frontend to a read, an operation and a store, with the array and the index evaluated once.
- *Slices are references.* The interpreter's slices share a buffer. The C backend passes the pointers it always passed, without `restrict`, and writes through a character type, which C's aliasing rules allow.
- *Memory in the prover.* In a function that can store, itself or in a call, memory is one array of bytes indexed by address, held like a local variable, and a slice is an address and a length. The parameters' addresses are unconstrained, so every way they can overlap is covered. Loops and modular calls that may write replace memory with an unknown one. The stored value is reduced modulo 256 in the encoding too, so that the fact "an element is between 0 and 255" stays true whatever is stored. Functions that cannot store keep one array per slice, and their queries did not change.
- *Copies.* `slice()` returns memory apart from the parameters and from earlier copies. The first version forgot all of memory at a copy, which was sound but proved nothing after one. An exact `lambda` proved the true goals in 0.06 s and made Z3 run out of time on the false ones, which then had no counterexample. The definition is now instantiated by hand at each address that is read.
- *Clauses* read the bytes at the time they speak of, and cannot call a function that writes. A recursive function's measure is evaluated on the memory at entry.
- *Effects.* `mutate(param)` is inferred through views, reassigned locals and calls, and checked against `"effects { .. }"`.
- *What a call left behind is part of its result.* `zoni run`, executables, addon runners, `zoni diff` and `zoni challenge` show and compare the bytes of every argument the function may write. A mutant that drops a write is a new family of `zoni challenge`.
- *Shared memory at the addon boundary* is copied before a call that reads it (E28). Writes to a copy would be lost, so an argument the function may write must be over unshared memory, or the call throws a TypeError.
- *The Rust and Rattle backends refuse* a program with a store: their slices are Rust borrows, which cannot overlap.

**Also changed.** The default end of `slice` and `subarray` is the constant `Infinity`, which the prover encoded in floating point. It is now the length. Queries about slices with a default end went from between 4 and 16 seconds to about 0.1 seconds in the new soundness tests, run five at a time.

The trap proofs of a build run under a fixed Z3 resource budget so that the machine's load does not matter, with a wall-clock limit of 30 seconds per query behind it. The comparison below found that limit deciding: with other jobs running, `ts_optional_params.ts` and `ts_infer_return.ts` built with different sets of proved functions from one run to the next, with old and new versions alike. Losing a proof only keeps checks, but TRUST.md said it could not happen. The limit is now two minutes, as for strict builds, and TRUST.md states it.

**Results.**
- *Corpus:* 63 of 3138 functions are eligible, 57 before. The six new ones are fflate's `wbits`, `wbits16`, `wfblk` and `wbytes`, and noble-hashes' `setBig32` and `setLittle32`. Copied out of the corpus with the directive added, each agrees with Node in 400 generated cases, in both interpreters and compiled. Assigning to an element blocked 200 functions, and nearly all of them have other blockers.
- *Conformance:* `tests/conformance/element_writes*.ts`, 2,712 cases across Node, Core, lowered Core, the executable and the addon under Node and Bun, no mismatch.
- *Soundness:* `tests/soundness/ts_element_writes.ts` states 27 expectations: overlapping parameters, views, copies and copies of copies, loops, inlined and modular calls, measures over bytes, conversion. 
- *Existing programs* (main 18a0fe9 against this change, the 181 `.ts` and `.zn` files of `tests` except `tests/reject`, `examples` and `bench`). The text of the queries sent to Z3 is the same for every file, with and without `--lowered`, except two that use `slice` or `subarray` with a default end (the change above) and one that exceeded the time limit (`bench/params/helpers.ts --lowered`). Of the results compared, 1,429 are the same and no function lost a proof; 34 of the comparisons ran out of time on a loaded machine.

**Independent adversarial review (the eighteenth).** About 840 random programs (476,000 runs) with views, copies, loops and calls that overlap, under Node, both interpreters, the executable and the addon, 117 of them with the C built with ASan and UBSan; about 890 `ensures` and 340 invariants reported as proved, each checked on 3,000 inputs, most of them overlapping; and `mutate(..)` against the arrays actually changed for 657 functions. It found no defect in the prover's memory model, the C backend, the addon or the effects, and two in the TypeScript frontend, one of them critical. Its verdict was to ship after fixes.

| Finding | Fix |
| --- | --- |
| **The index of `a[i] op= v` and `a[i]++` was evaluated twice.** With `a[next(a)] += 1`, where `next` writes, every engine disagreed with Node, and since the mistake was in the translation to Core, Z3 proved contracts that are false in JavaScript and a strict build accepted them. No test had a call that writes in the index of a compound assignment | The index becomes a variable, as the comment said it did. `indexOnce` in `element_writes_compound.ts`, `once` and `twice` in `tests/soundness/ts_element_writes.ts` |
| **A panic replaced the diagnostics.** The new check of clauses walked the calls of a module from which functions that did not translate were missing, so a file with an unrelated error could crash `check`, `prove`, `build` and `diff` | The check runs only on complete modules, in the frontend and in the Core checker. `tests/reject/error_before_call.ts` |
| Older: `if (f(a.slice())) ..` was refused with an internal error (ZC0001), because the copy was placed in the first branch | It is placed before the `if`. `copyInCondition` in `element_writes_memory.ts` |
| Older: executables printed some numbers just below a power of two with a digit too many (`2 ** -24` as `5.9604644775390625e-8`) | The digits on the other side are tried too. Compared with Node on 810,489 numbers: every power of two with its neighbors, and random bit patterns. `tests/conformance/number_display.ts` |
| Not reproduced: a counterexample that Z3 gives only in part could panic | It is no counterexample |

After the fixes, 52 more random programs with calls in such indices (58,000 runs) agree.

**Found after merging**, while strings were being added: `f(a) === a[0]` and `f(a) !== a[0]`, where `f` writes to `a`, read the element before the call. A `number` compared with an element was translated by swapping the operands, which was harmless until calls could write. Every engine disagreed with Node, and a contract that is false in JavaScript could be proved. The review's random programs compared elements with calls only in the other order. The operands now stay in place: `callThenRead` in `element_writes_memory.ts`, `callFirst` and `readFirst` in `tests/soundness/ts_element_writes.ts`. The other places in the frontend that build an expression from operands were read for the same mistake; none reorders them.

**Known limits.**
- `Uint8Array` only. No `set`, `fill` or `copyWithin`, and no creation of arrays other than by `slice`.
- An assignment is not an expression (`x = a[i] = v`, `return a[i]++`).
- `ensures` cannot name an element's old value.
- A loop that writes forgets all of memory, also bytes that it cannot reach. An invariant has to state what survives.
- No proof about the compiled code: that is the Rattle path, which refuses writes.

## 2026-12-27 · E36: Counters the proof does not need

**Question.** The helper-based JSON validator (`bench/params/helpers.ts`, E31, E34) still ran with its checks. Three obligations of `scan` were not proved, all "the number stays an exact integer": `values++`, `depth++` and `depth--`. The plan was to bound the counters in number lowering or with invariants.

**No bound is needed.** Exactness is not a property of the program. The prover reads a loop-carried `number` that starts as an integer as a mathematical integer, which is fast, and owes a proof that the reading is right. `values` is counted and returned, and decides nothing that could trap.

**Change.** When the first thing that fails in a function's trap proof is exactness, the prover tries again (`Options::retry_as_doubles`, `prove_reading`). Loop-carried `number`s are then doubles about which nothing is known, the results of `+ - * / %` on doubles are unknown, and ToInt32 of one is any integer of its type. That forgets facts and assumes none: the program's own values are among those considered. The second attempt counts only if every one of its obligations is proved. The first version computed the arithmetic in Z3's floating-point theory, which is exact and did not finish on `scan` in four minutes.

Only builds and `zoni prove --lowered` do this. `zoni prove` still reports a number that may stop being an exact integer, which is worth knowing about a program.

**Results.**
- Every function of the validator but the benchmark's own entry is proved free of traps, and compiled without checks: `scan`, its helpers, `validateJson`, `jsonDepth` and `jsonValues`. The build takes 35 seconds.
- `python3 bench/params/run.py BEFORE AFTER --n 10000 --runs 15` (main b6bfd3b against this change, load average 3 to 4, mostly from the desktop):

| Build | min | median | max | median throughput |
| --- | --- | --- | --- | --- |
| before (checks kept) | 740 ms | 747 ms | 767 ms | 335 MB/s |
| after (checks omitted) | 639 ms | 645 ms | 653 ms | 388 MB/s |

- `tests/conformance/zn_double_counters.zn` has a counter that decides nothing (proved) and three functions whose cast, index or branch depends on one (not proved, and they still trap). `counters_read_as_doubles` builds them, and the validator.
- *Other programs* (which functions `zoni build` compiles without checks, for each `.ts` and `.zn` file of `tests` except `tests/reject`, `examples` and `bench`): 47 functions in 17 files gained it, among them the HTTP example's `parseUint`, and none lost it. `bench/http/bench.ts` ran out of time with both versions. Two of the 47 (`lossyHash`, `sumToUnbounded`) have contracts that are not proved, and still are not: a contract over a `number` is checked on the source, and the build says only that the function cannot trap.

**Independent adversarial review (the nineteenth).** 816 random `.zn` programs and 227 TypeScript ones, all of which need the second reading, showed no difference and reached no omitted check, and repeated builds were identical. The verdict was to ship. The one serious finding is older than this entry: main b6bfd3b has it.

| Finding | Effect | Fix |
| --- | --- | --- |
| An invariant assumed at the loop head lost the conditions under which its reading in exact integers is right. `n + 2 ** 53 === 2 ** 53` is true of the double 1, was proved on entry and assumed as `n === 0` | `zoni prove` and `--strict` reported a false contract as proved. No omitted check was reached: a build uses only clauses it inferred | The clause is known only where the integer reading is exact (`contract_expr`). The same holds of a callee's `ensures`. `rounded` (not proved) and `exactSum` (still proved) in `tests/soundness/ts_loops.ts` |
| `zoni prove --lowered` tried the second reading by a different rule from a build | It could report a failure in a function that the build compiles without checks | One rule: the first failure is exactness. `gap` in `tests/conformance/zn_double_counters.zn` |
| The output did not say which reading a proof used | Unclear reports | The text, `--json` (`"doubles"`) and `--smt` say so |
| TRUST.md: "its function keeps its checks" after a two-minute query | Not so when that query is about exactness and the second reading then succeeds | Reworded |

**Lost proofs.** Over every program of `tests` (except `tests/reject`), `examples` and `bench`, the invariant fix changed one result: `f` in `tests/strict/clause_numbers.zn` is no longer proved. It reads `xs[100000000]` of any array, and was proved only by assuming a contract that its callee does not meet.
