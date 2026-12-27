# Zoni Core specification (v0)

Zoni Core is the language every frontend lowers into and every backend consumes. This document is normative. The reference interpreter (`compiler/interpreter`) is its executable form. When they disagree, the disagreement is a bug in one of them, and the conformance suite should grow a case that exposes it.

## Values and types

| Type | Values |
| --- | --- |
| `()` | The unit value |
| `bool` | `true`, `false` |
| `u8` `u16` `u32` `u64` `usize` `i8` `i16` `i32` `i64` | Mathematical integers in the type's range. `usize` is 64 bits on every supported target |
| `f64` | IEEE 754 binary64, including `-0`, infinities and NaN |
| `&[T]` | A borrowed view of a sequence of `T`. Views may overlap. Only `js_store` writes through one |
| `Vec<T>` | An owned heap buffer. Creating one is an allocation |
| `Option<T>` | `None` or `Some(v)` |
| struct | A record of named fields (reserved, not yet produced by a frontend) |

**Slice invariant.** A slice holds at most 2^53 − 1 elements (the ECMAScript limit for typed arrays). Backends may rely on this, for example to convert a length to `i64` without a check.

## Functions and statements

A function has typed parameters, a return type, a set of locals, and a body. Every local is bound exactly once by `let` (or by a let-expression) before use. A local is mutable only if declared so. A function whose return type is not `()` must not reach the end of its body. The checker (`compiler/core/src/check.rs`) rejects such functions conservatively.

| Statement | Meaning |
| --- | --- |
| `let x = e` | Evaluate `e` and bind `x` |
| `x = e` | Evaluate `e` and update the mutable local `x` |
| `if c { A } else { B }` | Evaluate `c`, then run one block |
| `while c { B } step { S }` | Loop: evaluate `c`, stop if false, run `B` then `S`. `continue` in `B` jumps to `S`. `break` in `B` or `S` leaves the loop |
| `return e` | Leave the function with `e` |
| `x.f.g = e` | Update one field path of a mutable struct local |
| `js_store(s, i, v)` | ECMAScript integer-indexed set on a `&[u8]`. Evaluate `s`, `i` and `v` in that order. If `i` (an `f64` or an integer) is integral and in `[0, len(s))`, the element becomes `v` (a `u8`). Otherwise nothing happens. Never traps. Every view that covers the element sees the write. The `.zn` frontend never emits it, so slices are read-only there |

Loops carry optional **invariants**: boolean clauses that hold each time the condition is about to be evaluated. They are checked under contract semantics (below). Loops may also carry a **termination measure** (`decreases`): integer or `f64` clauses, under contract semantics, compared lexicographically by value. Whenever an iteration finishes and the loop goes back to its condition, every clause's value at the start of that iteration was a natural number (an integer clause non-negative; an `f64` clause finite, integral and non-negative, with `-0` as zero, so never NaN or infinite) and the measure is now lexicographically smaller. A function's measure constrains the calls within its call-graph cycle in the same way, comparing the callee's measure on its arguments with the caller's on entry. Measures do not change what a program computes: they are claims, which `zoni prove` checks and the interpreter checks when asked (`--contracts`: `termination measure did not decrease`), and never otherwise evaluates. Calls made while a contract clause or a measure is evaluated are not calls of the program and check no measure. A call satisfies its measure obligations only if it meets the function's `requires`; a proved measure claims termination for those calls only.

**In-out parameters** model exclusive borrows (`&mut T`). The callee works on a copy, and the caller's place (a local or a field path of one) receives the final value when the call returns. Each in-out argument must be a mutable place. In-out arguments of one call must not overlap, and no other argument of that call may read them. Under those rules, copy-in/copy-out cannot be told apart from passing a pointer.

**Contracts.** `requires` clauses are evaluated on entry. `ensures` clauses are evaluated on return, with `result` for the return value and `old(p)` for a parameter's entry value. In contract clauses integer arithmetic is mathematical: it cannot overflow, and comparisons are on the true values. Clauses read the elements of slices as they are when the clause is evaluated: on entry, on return, at the loop head. A clause must not call a function that can run a `js_store`; the checker rejects it. A call in a contract clause must meet the callee's `requires`. A called function runs with machine arithmetic, as it does outside clauses. The prover reasons about such a call only through the callee's code when the callee is loop-free and not recursive. Otherwise it treats the result as unknown, never assumes the callee's `ensures`, and cannot show the clause is well-defined (journal E29). `effects`, `allocations` and `panics never` are static claims checked by `zoni verify`. The interpreter checks the boolean clauses when asked (`zoni run --contracts`), and traps with `precondition violated`, `postcondition violated` or `loop invariant violated`.

## Evaluation order

Every operand is evaluated left to right, exactly once, before the operation (except `&&`, `||` and `if c { a } else { b }`, which evaluate only what they need). Call arguments are evaluated left to right before the call. Intrinsic arguments are all evaluated before the intrinsic runs.

## Traps

A trap ends the program's current top-level call with a reported reason and location. Traps are the only failure mode. There are no exceptions.

| Trap | Raised by |
| --- | --- |
| arithmetic overflow | `+ - *` and unary `-` on integers when the result is out of range, and `MIN / -1` |
| division by zero | integer `/` and `%` with a zero divisor |
| index out of bounds | `s[i]` with `i >= len(s)`, and `subslice` outside the view |
| shift amount too large | `<<`, `>>` with an amount outside `[0, bits)` |
| unwrap of None | `unwrap(None)` |
| value does not fit the target type | a checked numeric cast whose value is out of range or not integral |
| call depth limit exceeded | resource exhaustion (the limit is an implementation parameter) |

## Operations

**Integers.** Arithmetic is exact and checked. `/` truncates toward zero and `%` takes the sign of the dividend. Bitwise `& | ^ ~` work on the two's complement representation. `<<` discards bits shifted out. `>>` is arithmetic on signed types and logical on unsigned types. Wrapping and saturating forms are intrinsics.

**f64.** IEEE 754 binary64 with round-to-nearest-even. `%` is `fmod` (the result has the sign of the dividend). Comparisons are IEEE: NaN is unordered and `-0 == +0`.

**Casts** (`e as T`): integer to integer is checked. Integer to f64 rounds to nearest, which is exact for magnitudes up to 2^53. f64 to integer is checked: the value must be integral and in range. f64 to f64 is the identity.

**Slices.** `len(s)` is a `usize`. `s[i]` traps out of bounds and `s.get(i)` returns an `Option`.

**Let-expressions.** `{ let x = a; b }` binds `x` to `a` for the evaluation of `b`.

## Intrinsics

| Intrinsic | Signature | Meaning |
| --- | --- | --- |
| `js_index` | `(&[T], f64) -> Option<T>` | ECMAScript integer-indexed get. `Some` iff the index is finite, integral and in `[0, len)`. `-0` reads element 0 |
| `js_to_number` | `(Option<int>) -> f64` | `None` gives NaN. `Some(v)` gives `v` |
| `js_to_int32` | `(f64) -> i32` | ECMA-262 ToInt32: NaN and infinities give 0, otherwise truncate and reduce modulo 2^32 |
| `js_to_uint32` | `(f64) -> u32` | ECMA-262 ToUint32 |
| `js_to_uint8` | `(f64 or int) -> u8` | ECMA-262 ToUint8: NaN and infinities give 0, otherwise truncate and reduce modulo 2^8 |
| `wrapping_add/sub/mul` | `(int, int) -> int` | Exact result reduced modulo 2^bits |
| `wrapping_shl/shr` | `(int, u32) -> int` | Shift by `amount mod bits` |
| `saturating_add/sub` | `(int, int) -> int` | Exact result clamped to the type's range |
| `is_some`, `unwrap`, `unwrap_or` | | Option access. `unwrap(None)` traps |
| `to_vec` | `(&[T]) -> Vec<T>` | Copy into a new heap buffer. **Allocation** |
| `as_slice` | `(Vec<T>) -> &[T]` | Borrow a buffer. No copy |
| `subslice` | `(&[T], usize, usize) -> &[T]` | `[lo, hi)`. Traps unless `lo <= hi <= len` |
| `js_subarray` | `(&[T], f64, f64) -> &[T]` | ECMAScript `subarray` clamping (relative indices, NaN as 0). No copy |
| `ascii_lower` | `(u8) -> u8` | Maps `A`–`Z` to `a`–`z` |
| `f64_floor/trunc/abs` | `(f64) -> f64` | `Math.floor`, `Math.trunc`, `Math.abs` |
| `f64_min/max` | `(f64, f64) -> f64` | `Math.min`/`Math.max` of two numbers: NaN-propagating, and `-0 < +0` |

## Effects

The inferred effect set of a function is the union of its body's effects and its callees' effects. There are three effects. `alloc` covers `to_vec`. `mutate(p)` covers a `js_store` that may write to the bytes parameter `p` views, directly, through a view or in a call. `panic` covers any reachable trap other than resource exhaustion. See `compiler/verification`.

## Display

Results are shown the way JavaScript's `String(v)` would show the corresponding TypeScript value: `Number::toString(10)` for f64 (shortest round-trip digits, with ties going to the even digit), decimal for integers, `true`/`false`, and `undefined` for `None` and `()`. For a function that may write to its arguments' bytes, the bytes of each such argument that the call changed follow: `undefined [arg 1 = hex:00ff]`.

## Versioning

This is Core v0. Any change to the meaning of an existing operation is a new version, recorded in `docs/JOURNAL.md`, with conformance cases that distinguish the old and new behavior.
