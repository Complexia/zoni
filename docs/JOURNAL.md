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
