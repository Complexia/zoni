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
| Parameter types | `number`, `boolean`, `Uint8Array` (a borrowed, read-only view; `Uint8Array<ArrayBuffer>`, `<ArrayBufferLike>` and `<SharedArrayBuffer>` are the same view), `number \| undefined`. Optional `x?: number` and defaults `x = d`, `x: number = d` for `number` parameters (below) |
| Return types | `number`, `boolean`, `void`, `number \| undefined`, annotated or inferred (below) |
| Statements | `const`, `let`, `if`/`else`, `while`, `do`/`while`, `for (;;)`, `break`, `continue`, `return`, blocks, expression statements |
| Assignments | `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `<<=`, `>>=`, `>>>=`, `&=`, `\|=`, `^=`, `++`, `--` on local variables, as statements |
| Operators | `+ - * / %` on numbers, `< <= > >=`, `===`, `!==`, `& \| ^ ~ << >> >>>`, unary `- + !`, `&&`/`\|\|` on booleans, `??`, `?:` |
| Values | Number and boolean literals, `undefined`, `NaN`, `Infinity`, `Number.MAX_SAFE_INTEGER` and the other `Number` constants, module-level `const` bindings of number and boolean literals (below) |
| Bytes | `.length`, `bytes[i]`, `bytes.subarray(begin?, end?)` (a view, no copy), `bytes.slice(begin?, end?)` (a copy: an allocation) |
| Math | `Math.floor`, `Math.trunc`, `Math.abs`, `Math.min(a, b)`, `Math.max(a, b)` |
| Calls | Other `"use native"` functions in the same file, including recursion. Missing trailing arguments for optional and default parameters are `undefined` |
| Narrowing | `x !== undefined && ..x..`, `x === undefined \|\| ..x..`, `x !== undefined ? ..x.. : ..`, and `if (x === undefined) return ..` before uses of `x`. These narrow a `const` or, in `ensures`, `result` |
| Contracts | Directives after `"use native"`: `"requires <expr>"`, `"ensures <expr>"` (with `result`), `"allocations N"`, `"effects { .. }"`, `"panics never"`. `zoni prove` checks them with Z3 under exact IEEE-754 semantics |
| Loop invariants | `"invariant <expr>"` directives at the start of a loop body: they hold each time the loop tests its condition. Plain TypeScript ignores them |

## Rejected (for now)

Strings and template literals, objects, arrays, classes, closures, `null`, BigInt, `**`, loose equality (`==`, `!=`), `switch`, `try`/`throw`, `for…in`/`for…of`, labels, `var`, destructuring, rest parameters, optional and default parameters other than `number`, contracts on functions with a default parameter, module-level bindings other than literal `const`s, imported names, generics, `async`/generators, calls to functions without `"use native"`, assignments used as values, and `&&`/`||` on non-booleans (they return an operand, not a boolean). Each produces a diagnostic. See [DIAGNOSTICS.md](DIAGNOSTICS.md).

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
| `function f(x: number, k = 2)` | `fn f(x: f64, k$arg: Option<f64>)`, starting with `let k = if is_some(k$arg) { unwrap(k$arg) } else { 2.0 }` |
| `f(1)` for that `f` | `f(1.0, None)` |
| `const K = 48` read in a native function | `48.0` |

## Inferred return types

A function without a return type annotation gets one from its body: the types of the values its `return` statements give (`undefined` for `return;`), plus `undefined` if it can reach its end. The function is then translated exactly as if it had been annotated with that type, so every value is checked against it as usual.

| Returned | Inferred |
| --- | --- |
| nothing, `return;` or `undefined` only | `void` |
| only booleans | `boolean` |
| only numbers, and it cannot reach its end | `number` |
| numbers, element reads (`bytes[i]`), `number \| undefined` values and `undefined` | `number \| undefined` |
| anything else (`boolean \| undefined`, a number and a boolean, a `Uint8Array`) | rejected (`ZT0102`) |

An element read is `number | undefined` even though TypeScript types it `number`: out of range it is `undefined`. A function whose return type depends on its own, through calls to unannotated functions, is rejected (`ZT0102`); TypeScript cannot infer it either. Async functions and generators are not inferred.

## Module-level constants

A top-level `const X = <literal>`, where the literal is a number (possibly negated, as in `-0`) or a boolean, with no type annotation or the matching `number`/`boolean`, is read by native functions as that literal. Nothing else at the top level is: not `let`, not computed initializers (`const K = 1 << 4`), not enums, and not imported names, since a file is analyzed alone.

Reading a `const` before its declaration has run throws a `ReferenceError`, so Zoni accepts a read only when the constant is always initialized by the time the function can run:
- a function declaration is hoisted, so it can be called before the rest of the module runs. It may read `X` only if the module evaluates no imports (an import cycle could call it first; `import type` is fine) and everything that runs before `X`'s declarator only declares things: every earlier top-level statement, and every earlier declarator of the same `const` (in `const Y = f(1), X = 3`, `f` runs first). Declaring things means functions, types, and names bound to literals or function values; a destructuring pattern does not count, since its defaults run code;
- an arrow function or function expression bound to a `const` (`zoni analyze`) exists only once its own statement has run, so it may read constants declared in earlier statements.

Otherwise the read is rejected (`ZT0201`).

## Optional and default parameters

`x?: number` (also `x?: number | undefined`) is a `number | undefined` parameter. `x = d` or `x: number = d` takes `d`, which must be a `number`, whenever the argument is `undefined`, whether it was left out or passed explicitly. Defaults are evaluated left to right on entry, only when needed, with the earlier parameters in scope; reading a later parameter is a temporal dead zone error (`ZT0203`). A native caller may leave out trailing optional and default arguments; each missing one is `undefined`. Defaults of other types are rejected, and so are `requires`/`ensures` clauses on a function with a default parameter, since a clause speaks of the arguments before the defaults apply. A `number | undefined` parameter has no command-line form, so an exported function with one is not an entry point of an executable: `zoni check` warns (`ZT0106`), `zoni build` leaves it out, and `zoni diff` tests it only through other exported functions (a `// @case` line for it is an error). A `// @case` line cannot pass standard input (`-`) as an argument; `hex:..` and `@file` can be used for a `Uint8Array`.

## Proofs

`zoni prove file.ts` encodes `number` exactly, as IEEE-754 binary64 in Z3's floating-point theory, together with JavaScript's conversions (`ToInt32`, `ToUint32`, integer-indexed reads, `subarray` clamping, `%` as `fmod`, `Math.min`/`max` with `-0 < +0`). Counterexamples use real doubles (NaN, infinities, `-0`) and are replayed in the interpreter before they are reported.

The encoding keeps a value that is provably an exact integer (|v| ≤ 2^53, never `-0`, possibly NaN behind a flag) in linear integer arithmetic. Byte arithmetic and comparisons, such as the four-byte reader, therefore prove in milliseconds. A loop-carried `number` that enters a loop as an exact integer stays one at the loop head. That is not assumed: every sum, difference or product that could pass 2^53, and every back edge that brings a non-integer, adds an obligation "the number stays an exact integer". FNV-1a written with `*` instead of `Math.imul` fails it, correctly: the product reaches 2^56, and JavaScript rounds it. Floating-point division and products of arbitrary doubles are bit-blasted and can time out. They are reported as unknown, never as proved. `tests/soundness/ts_numbers.ts` collects the edges.

## Temporal dead zone and shadowing

Using a `let`/`const` before its declaration in the same block is a `ReferenceError` in JavaScript. Zoni rejects it statically (`ZT0203`) instead of resolving the name to an outer binding. The same holds for a parameter read by an earlier parameter's default.

Any local, parameter or top-level declaration hides the global of the same name, including while it is in its temporal dead zone: with `const Math = 5` later in the block, or a parameter `Math` after the default being evaluated, `Math.abs(x)` is a TDZ error, never the builtin. Likewise a local or parameter hides a native function of the same name, so `g(g)` with a parameter `g` is a call of a number, which is rejected. A `let` or `const` in the function body that reuses a parameter's name is a JavaScript `SyntaxError`, and is rejected (`ZT0001`).

## Early errors

JavaScript rejects a whole file that contains an early error before running any of it. Which constructs are early errors depends on how Node loads the file, so Zoni first decides that the way Node 26 does:

- `.mts` (and `.mjs`) is an ES module, `.cts` (and `.cjs`) is CommonJS.
- Any other file (`.ts`, `.tsx`) takes the `"type"` of the nearest `package.json` above it: `"module"` or `"commonjs"`. The nearest `package.json` decides even without a `"type"` (or with another one, such as `"Module"`). Node refuses to load the file ("Invalid package config", and `ZT0001`) when that `package.json` cannot be read, is not UTF-8, is not a JSON object after one optional byte order mark, or has a `"type"` or `"name"` that is not a string (in any duplicate entry; the last `"type"` counts). Node's JSON reader does not check the values of other fields; Zoni does, so it rejects a few malformed files that Node accepts, such as `{"a": [1,,2]}`.
- Node decides by the file's real path: through a symbolic link, the extension and the nearest `package.json` of the file it points to count.
- Otherwise Node's syntax detection decides: the file is an ES module if it has an `import` or `export` statement that type stripping keeps, `import.meta`, a top-level `await`, or a top-level `let`, `const` or `class` named `require`, `module`, `exports`, `__filename` or `__dirname`; else it is CommonJS. Type-only statements do not count: `import type`, `import type x = require("..")`, `export type`, `export interface`, `export declare` and an exported namespace that holds only types (`export namespace N { export type T = number }`) are erased first (`import { type X } from ".."` is kept, as `import {} from ".."`).

An ES module is strict mode code throughout, and its top-level function declarations are lexical, like `let`. A CommonJS file is the body of a function: it is sloppy mode code, except under a `"use strict"` directive at the start of the file or of a function, and in classes (their names included); and its top-level function declarations are `var`-like. A `"use strict"` after statements that type stripping erases (`type`, `interface`, `declare`, `import type`, `export type`, an overload signature, a namespace of types) is at the start: Node sees it first. Node's type stripping adds one rule of its own: it parses every file with an `import` or `export` statement, type-only ones and `import .. = ..` included, as a module, and so rejects a reserved word or `await` as a binding anywhere in it, even when the stripped file runs as CommonJS.

Zoni reports these early errors as `ZT0001`:

- in strict mode code, two parameters with the same name; in any code, also for an arrow function, a method, or a parameter list with a default, destructuring or rest parameter (`f(x: number, x = 1)`). In sloppy mode code `f(x: number, x: number)` is valid, and the last `x` wins;
- a `"use strict"` directive in a function with a default, destructuring or rest parameter;
- a name declared twice with `let` or `const` in one block or one `for` head, or with `let`/`const` and with `var` in one block;
- at the top level, a name declared twice among `let`, `const`, `class` and imports, or declared with one of those and with `var`, where a `var` anywhere outside nested functions counts (`let a = 1` and `{ var a = 2 }`). In an ES module a function declaration counts like `let` (`function g() {}` and `var g = 3`, or two `function g`); in CommonJS like `var`;
- in CommonJS, a top-level `let`, `const` or `class` named like a parameter of the module wrapper (`const require = 1` in a `.cts` file), or an `import`, `export` or `import.meta` (in a `.cts` file or under `"type": "commonjs"`);
- in strict mode code, or in a file with an `import` or `export` statement, a parameter or binding named `eval`, `arguments`, `implements`, `interface`, `let`, `package`, `private`, `protected`, `public`, `static` or `yield`; in an ES module or a file with an `import` or `export` statement, also `await`; in any code, a `let`, `const` or `class` named `let`; and anywhere, a class (declaration or expression, at any depth) named with one of the words reserved in strict mode code, `eval` or `arguments`, since a class is strict mode code;
- a file whose nearest `package.json` Node refuses (see above).

Function overloads, `var` declared twice, and shadowing in an inner block or a loop body are valid and accepted (`tests/conformance/ts_early_ok.ts`). Inside a native function, `var` is not supported (`ZT0101`), also where it repeats a `var` or a parameter, which is valid JavaScript (`tests/reject/var_redeclared.ts`). The top-level checks cover every file; the checks on parameters, blocks and `for` heads cover native functions, the only code Zoni compiles. They are targeted checks, not the full set of ECMAScript early errors: the rest are reported only where the parser reports them (`tests/reject/early_*.ts`). `tests/commonjs/` has CommonJS files that are accepted and agree with Node, and files of each module kind that Node and Zoni both reject.

## Boundary

The standalone executable receives a `Uint8Array` as a borrowed byte view that stays attached and unchanged for the duration of the call. This assumption appears in every evidence report. Resource exhaustion (deep recursion) is a trap in Zoni and a `RangeError` in JavaScript. Differential tests treat the two as equivalent.
