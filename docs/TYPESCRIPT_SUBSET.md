# The native TypeScript subset (v0)

A function opts in by starting its body with the directive `"use native"`. Every other function in the file is left to the existing TypeScript toolchain. Zoni either translates an opted-in function into Core with its JavaScript meaning intact, or rejects it with a stable diagnostic code, a location and a reason. It never translates a function approximately.

## Principles

1. **TypeScript types are claims, not evidence.** `bytes[i]` has the static type `number`, but it evaluates to `undefined` when `i` is out of range. Zoni tracks the run-time type: element reads are "byte or `undefined`" until a check proves otherwise. A type assertion (`as`, `!`, `satisfies`, `<T>x`) changes nothing at run time, so it changes nothing in the translation.
2. **Preserve observable behavior.** Numbers are IEEE doubles. Bitwise operators go through ToInt32/ToUint32. `%` is `fmod`. Evaluation is left to right. `-0`, NaN and the infinities behave as in JavaScript.
3. **Optimize only with proof.** Integer arithmetic, unchecked indexing and narrower representations come from `zoni-codegen`'s number lowering, which applies them only where an analysis proves they agree with the double-precision semantics.

## Supported

| Area | Supported |
| --- | --- |
| Declarations | Top-level `function` and `export function` with `"use native"` |
| Parameter types | `number`, `boolean`, `Uint8Array` (a borrowed, read-only view) |
| Return types | `number`, `boolean`, `void`, `number \| undefined` |
| Statements | `const`, `let`, `if`/`else`, `while`, `do`/`while`, `for (;;)`, `break`, `continue`, `return`, blocks, expression statements |
| Assignments | `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `<<=`, `>>=`, `>>>=`, `&=`, `\|=`, `^=`, `++`, `--` on local variables, as statements |
| Operators | `+ - * / %` on numbers, `< <= > >=`, `===`, `!==`, `& \| ^ ~ << >> >>>`, unary `- + !`, `&&`/`\|\|` on booleans, `??`, `?:` |
| Values | Number and boolean literals, `undefined`, `NaN`, `Infinity`, `Number.MAX_SAFE_INTEGER` and the other `Number` constants |
| Bytes | `.length`, `bytes[i]`, `bytes.subarray(begin?, end?)` (a view, no copy), `bytes.slice(begin?, end?)` (a copy: an allocation) |
| Math | `Math.floor`, `Math.trunc`, `Math.abs`, `Math.min(a, b)`, `Math.max(a, b)` |
| Calls | Other `"use native"` functions in the same file, including recursion |
| Narrowing | `x !== undefined && ..x..`, `x === undefined \|\| ..x..`, `x !== undefined ? ..x.. : ..`, and `if (x === undefined) return ..` before uses of `x`. These narrow a `const` or, in `ensures`, `result` |
| Contracts | Directives after `"use native"`: `"requires <expr>"`, `"ensures <expr>"` (with `result`), `"allocations N"`, `"effects { .. }"`, `"panics never"`. `zoni prove` checks them with Z3 under exact IEEE-754 semantics |
| Loop invariants | `"invariant <expr>"` directives at the start of a loop body: they hold each time the loop tests its condition. Plain TypeScript ignores them |

## Rejected (for now)

Strings and template literals, objects, arrays, classes, closures, `null`, BigInt, `**`, loose equality (`==`, `!=`), `switch`, `try`/`throw`, `for…in`/`for…of`, labels, `var`, destructuring, default/optional/rest parameters, generics, `async`/generators, calls to functions without `"use native"`, assignments used as values, and `&&`/`||` on non-booleans (they return an operand, not a boolean). Each produces a diagnostic. See [DIAGNOSTICS.md](DIAGNOSTICS.md).

## Notable translations

| TypeScript | Core |
| --- | --- |
| `bytes[i]` | `js_index(bytes, i)`: `Option<u8>` |
| `bytes[i] + 1` | `js_to_number(js_index(bytes, i)) + 1.0`. Out of range this is NaN, as in JavaScript |
| `bytes[i] === bytes[j]` | Equal when both are in range and equal, **or both are `undefined`** |
| `a \| b` | `js_to_int32(a) \| js_to_int32(b)` as `f64` |
| `if (x)` on a number | `x != 0 && x == x` (0, −0 and NaN are falsy) |
| `x ?? d` | `is_some(x) ? x : d`, where `d` runs only if needed |
| `do { B } while (c)` | `while true { B } step { if !c { break } }`, so `continue` re-tests `c` |
| Falling off the end of a `number \| undefined` function | `return None` |

## Proofs

`zoni prove file.ts` encodes `number` exactly, as IEEE-754 binary64 in Z3's floating-point theory, together with JavaScript's conversions (`ToInt32`, `ToUint32`, integer-indexed reads, `subarray` clamping, `%` as `fmod`, `Math.min`/`max` with `-0 < +0`). Counterexamples use real doubles (NaN, infinities, `-0`) and are replayed in the interpreter before they are reported.

The encoding keeps a value that is provably an exact integer (|v| ≤ 2^53, never `-0`, possibly NaN behind a flag) in linear integer arithmetic. Byte arithmetic and comparisons, such as the four-byte reader, therefore prove in milliseconds. A loop-carried `number` that enters a loop as an exact integer stays one at the loop head. That is not assumed: every sum, difference or product that could pass 2^53, and every back edge that brings a non-integer, adds an obligation "the number stays an exact integer". FNV-1a written with `*` instead of `Math.imul` fails it, correctly: the product reaches 2^56, and JavaScript rounds it. Floating-point division and products of arbitrary doubles are bit-blasted and can time out. They are reported as unknown, never as proved. `tests/soundness/ts_numbers.ts` collects the edges.

## Temporal dead zone

Using a `let`/`const` before its declaration in the same block is a `ReferenceError` in JavaScript. Zoni rejects it statically (`ZT0203`) instead of resolving the name to an outer binding.

## Boundary

The standalone executable receives a `Uint8Array` as a borrowed byte view that stays attached and unchanged for the duration of the call. This assumption appears in every evidence report. Resource exhaustion (deep recursion) is a trap in Zoni and a `RangeError` in JavaScript. Differential tests treat the two as equivalent.
