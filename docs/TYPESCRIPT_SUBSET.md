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
| Parameter types | `number`, `boolean`, `Uint8Array` (a borrowed view, read and written in place, below; `Uint8Array<ArrayBuffer>`, `<ArrayBufferLike>` and `<SharedArrayBuffer>` are the same view), `number \| undefined`. Optional `x?: number` and defaults `x = d`, `x: number = d` for `number` parameters (below) |
| Return types | `number`, `boolean`, `void`, `number \| undefined`, annotated or inferred (below) |
| Statements | `const`, `let`, `if`/`else`, `while`, `do`/`while`, `for (;;)`, `break`, `continue`, `return`, blocks, expression statements |
| Assignments | `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `<<=`, `>>=`, `>>>=`, `&=`, `\|=`, `^=`, `++`, `--` on local variables and on `Uint8Array` elements (`out[i] = v`, below), as statements. The index of an element assignment may itself step a local (`out[pos++] = v`) |
| Operators | `+ - * / %` on numbers, `< <= > >=`, `===`, `!==`, `& \| ^ ~ << >> >>>`, unary `- + !`, `&&`/`\|\|` on booleans, `??`, `?:` |
| Values | Number and boolean literals, `undefined`, `NaN`, `Infinity`, `Number.MAX_SAFE_INTEGER` and the other `Number` constants, module-level `const` bindings of number and boolean literals (below) |
| Bytes | `.length`, `bytes[i]`, `bytes.subarray(begin?, end?)` (a view, no copy), `bytes.slice(begin?, end?)` (a copy: an allocation) |
| Math | `Math.floor`, `Math.trunc`, `Math.abs`, `Math.min(a, b)`, `Math.max(a, b)` |
| Calls | Other `"use native"` functions in the same file, including recursion. Missing trailing arguments for optional and default parameters are `undefined` |
| Narrowing | `x !== undefined && ..x..`, `x === undefined \|\| ..x..`, `x !== undefined ? ..x.. : ..`, and `if (x === undefined) return ..` before uses of `x`. These narrow a `const` or, in `ensures`, `result` |
| Contracts | Directives after `"use native"`: `"requires <expr>"`, `"ensures <expr>"` (with `result`), `"decreases <expr>, .."` (below), `"allocations N"`, `"effects { .. }"` (`alloc`, `panic`, `mutate(param)`), `"panics never"`. `zoni prove` checks them with Z3 under exact IEEE-754 semantics |
| Loop invariants and measures | `"invariant <expr>"` and `"decreases <expr>, .."` directives at the start of a loop body, in any order: invariants hold each time the loop tests its condition, and the measure shows the loop ends (below). Plain TypeScript ignores them |

## Rejected (for now)

Strings and template literals, objects, arrays, classes, closures, `null`, BigInt, `**`, loose equality (`==`, `!=`), `switch`, `try`/`throw`, `for…in`/`for…of`, labels, `var`, destructuring, rest parameters, optional and default parameters other than `number`, contracts (`requires`, `ensures`, `decreases`) on functions with a default parameter, module-level bindings other than literal `const`s, imported names, generics, `async`/generators, calls to functions without `"use native"`, assignments to elements of anything but a `Uint8Array`, assignments used as values (other than a step in the index of an element assignment), and `&&`/`||` on non-booleans (they return an operand, not a boolean). Each produces a diagnostic. See [DIAGNOSTICS.md](DIAGNOSTICS.md).

## Notable translations

| TypeScript | Core |
| --- | --- |
| `bytes[i]` | `js_index(bytes, i)`: `Option<u8>` |
| `bytes[i] + 1` | `js_to_number(js_index(bytes, i)) + 1.0`. Out of range this is NaN, as in JavaScript |
| `bytes[i] === bytes[j]` | Equal when both are in range and equal, **or both are `undefined`** |
| `bytes[i] = v` | `js_store(bytes, i, js_to_uint8(v))`. Out of range it stores nothing |
| `bytes[i] += v` | `bytes` and `i` are evaluated once, then `bytes[i] = bytes[i] + v` |
| `a \| b` | `js_to_int32(a) \| js_to_int32(b)` as `f64` |
| `if (x)` on a number | `x != 0 && x == x` (0, −0 and NaN are falsy) |
| `x ?? d` | `is_some(x) ? x : d`, where `d` runs only if needed |
| `do { B } while (c)` | `while true { B } step { if !c { break } }`, so `continue` re-tests `c` |
| Falling off the end of a `number \| undefined` function | `return None` |
| `function f(x: number, k = 2)` | `fn f(x: f64, k$arg: Option<f64>)`, starting with `let k = if is_some(k$arg) { unwrap(k$arg) } else { 2.0 }` |
| `f(1)` for that `f` | `f(1.0, None)` |
| `const K = 48` read in a native function | `48.0` |

## Writing to byte arrays

`a[i] = v`, `a[i] op= v`, `a[i]++` and `a[i]--` write to a `Uint8Array` as JavaScript does (journal E35):

- **The value** is converted with ToUint8: truncated and reduced modulo 256, with NaN, the infinities and `undefined` as 0. `a[i] = 300` stores 44.
- **The index** names an element only if it is an integer in range (`-0` is 0). Otherwise the assignment does nothing: it neither fails nor makes the array longer. So a write never traps and needs no proof to be safe, but an index that is wrong is silent, as in JavaScript.
- **The order** is JavaScript's: the array, the index, then (for `op=`) the old element, then the value, then the write.
- **Memory is shared.** Two parameters may be the same array or overlap, `subarray` is a view of the same bytes, and a callee's writes are seen by its caller. Nothing assumes that arrays are apart: a read after a write through any other array is a new read, in the compiled code and in proofs. `slice` is a copy.

Assignments are statements. `x = (a[i] = v)` and `f(a[i]++)` are rejected, because the value of such an expression is the number assigned, not the byte stored.

In clauses, `a[i]` is the byte at the time the clause speaks of: `requires` on entry, `ensures` on return, an invariant or a loop's measure at the loop head, a function's measure on entry. A clause cannot call a function that writes (`ZT0401`), since clauses never run in the compiled code. There is no way to name an element's old value in `ensures`; pass or return what is needed.

A loop that writes, directly or in a call, forgets what memory held, so a fact about the bytes that must survive the loop needs an `"invariant"`. The same goes for a call to a function with an `ensures`: only that clause says what memory holds afterwards.

`zoni verify` infers `mutate(param)` for each parameter whose bytes the function may write, itself, through a view or in a call, and checks it against `"effects { mutate(out) }"`. `zoni run`, executables and `zoni diff` show what a call left in the arrays it may write: `4 [arg 1 = hex:00000007]`. A function that writes compiles with the C backend only. The Rust and Rattle backends refuse it: they pass arrays as Rust borrows, which must not overlap.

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

## Termination measures

A `"decreases e1, e2, .."` directive states a termination measure: a list of `number` expressions, compared lexicographically. In a loop body, next to the loop's `"invariant"` directives, it is over the variables in scope at the loop head; a loop states at most one. After `"use native"`, next to `"requires"`, it is the function's measure for recursion, over its parameters' values on entry, and every function in a recursive cycle needs one of the same length.

A measure is a contract expression, so it means what JavaScript computes: IEEE doubles, with NaN, the infinities and rounding. Where the measure must decrease, it must be a natural number. Wherever an iteration goes back to the loop's condition, and wherever a function in a recursive cycle calls one in the same cycle, Z3 must prove:
- each clause's value at the start of the iteration (on entry to the caller) is finite, integral and non-negative (`-0` counts as zero; NaN, `Infinity` and `0.5` do not);
- the value after the iteration (the callee's on its arguments) is lexicographically smaller, compared as numbers;
- the prover's reading of both is the value JavaScript computes: wherever it reads a `number` as an exact integer, every step stays within 2^53.

Nothing about a measure is assumed: a `number` is never taken to be an integer without that proof. A proved measure means what a proved contract does, for every call that meets the function's `requires`: such a call finishes (it returns or traps) rather than running forever. Outside the `requires` nothing is claimed; `countdownFloor` in `tests/strict/ts_terminates.ts` is proved, yet `countdownFloor(Infinity)` runs forever, in Node too. Measures are claims only, never part of the program: JavaScript never evaluates the directive, number lowering drops it, and the compiled code never evaluates it. The reference interpreter evaluates measures only under `zoni run --contracts`, where it checks the same thing as the proof ("termination measure did not decrease"); plain `zoni run` does not, so a measure that is slow or never returns changes nothing there. A call made while a measure or a contract clause is evaluated checks no measure itself, neither a loop's nor a recursive call's: it is not a call of the program, and checking it would evaluate measures inside measures without end when a measure calls a function of its own cycle. Running out of steps or call depth while evaluating a measure is reported as that, not as a measure that did not decrease. A measure's own failures (an index out of range, a callee's `requires`) are not checked: any total reading of it is a valid measure.

```typescript
export function indexOf(data: Uint8Array, b: number): number {
  "use native"
  for (let i = 0; i < data.length; i++) {
    "invariant i >= 0"
    "decreases data.length - i"
    if (data[i] === b) return i
  }
  return -1
}
```

The invariant is needed. The proof does not know that `i` only grows, so at the loop head `i` could be any exact integer, down to -2^53, where `data.length - i` rounds and stops decreasing. Likewise `n - i` over a `number` parameter `n` needs `n` to be finite and integral (`"requires"`), and `Math.floor(n)` is an integer for any finite `n`. A measure that is a mixture of exact integers and other `number`s is bit-blasted by Z3 and may come back unknown, never proved. There is no implicit measure for `for` loops (as `.zn` has): with doubles, `for (let i = a; i < b; i++)` need not end (`b = Infinity`, or `a = 2^53`, where `i++` no longer changes `i`), and a measure inferred from it would need the same obligations a written one has. `zoni build --strict` treats a stated measure as a requested guarantee, and the build evidence reports termination per function. Measures that cannot be read, a second measure on a loop or function, and measures of other types (`boolean`, an element read) are rejected (`ZT0401`).

## Temporal dead zone and shadowing

Using a `let`/`const` before its declaration in the same block is a `ReferenceError` in JavaScript. Zoni rejects it statically (`ZT0203`) instead of resolving the name to an outer binding. The same holds for a parameter read by an earlier parameter's default.

Any local, parameter or top-level declaration hides the global of the same name, including while it is in its temporal dead zone: with `const Math = 5` later in the block, or a parameter `Math` after the default being evaluated, `Math.abs(x)` is a TDZ error, never the builtin. Likewise a local or parameter hides a native function of the same name, so `g(g)` with a parameter `g` is a call of a number, which is rejected. A `let` or `const` in the function body that reuses a parameter's name is a JavaScript `SyntaxError`, and is rejected (`ZT0001`).

## Early errors

JavaScript rejects a whole file that contains an early error before running any of it. Which constructs are early errors depends on how Node loads the file, so Zoni first decides that the way Node 26 does:

- Node 26 strips types only from files named `.ts`, `.mts` or `.cts`, in lowercase. It runs any other file (`.tsx`, `.TS`, `.MTS`, `.Cts`, a `.js` or `.cjs` file with types) as JavaScript, where a type annotation is a `SyntaxError`. Through a symbolic link, the real path's extension counts (a `.js` link to a `.ts` file is stripped, a `.ts` link to a `.js` file is not). `zoni check` and the commands that compile (`build`, `run`, `diff`, `verify`, ..) refuse such a file with `ZT0001`. `zoni analyze` still scores `.tsx` files, read like `.ts` ones: the scoreboard measures TypeScript in general.
- `.mts` is an ES module, `.cts` is CommonJS.
- A `.ts` file takes the `"type"` of the nearest `package.json` above it: `"module"` or `"commonjs"`. The nearest `package.json` decides even without a `"type"` (or with another one, such as `"Module"`).
- Node does not parse that `package.json` as JSON. Its reader (simdjson's On-Demand API) indexes the file's tokens, walks the top-level object, and looks only at `name`, `main`, `type`, `exports`, `imports` and `scripts`. Zoni reads it the same way (`compiler/typescript/src/package.rs`). Node refuses the file ("Invalid package config", and `ZT0001`) when it cannot be read, is not UTF-8, has an unclosed string or an unescaped control character in a string, does not start with `{` (after one optional byte order mark) or does not end with `}`, has a top-level key that is not a string or is not followed by `:`, a top-level value not followed by `,` or `}`, a `"name"` or `"type"` (in any duplicate entry) that is not a string with valid escapes, an `"exports"` or `"imports"` string with an invalid escape, or an `"exports"`, `"imports"` or `"scripts"` object or array that does not close. Keys are compared as written (`{"typ\u0065": "module"}` has no `"type"`), values are unescaped (`"modul\u0065"` is `"module"`), and a `"type"` other than `"module"` or `"commonjs"` is ignored, also after a valid one (`{"type": "module", "type": "Module"}` is `"module"`). Other values are skipped by counting brackets of either kind, without looking inside (`{"a": [1,,2]}`, `{"a": tru}` and even `{"a": [}` are accepted), and nothing after the object's closing `}` is read, so `{"type": "commonjs"}}` and `{"type": "module"} {}` are accepted while `{"type": "module"} x` is not (its last token is not `}`). When Node's ES module loader looks up a `.ts` file's format, which it does to import the file (with `import` or `import()`, as the Node runner does) and to load one that is an ES module, it also parses the `"exports"` and `"imports"` it kept (the last object, array or string of each) with `JSON.parse` if they start with `{` or `[`, and fails if they are not valid JSON. Zoni rejects such a `.ts` file (`ZT0001` too), CommonJS ones included, although `node f.ts` runs a CommonJS one directly; `.cts` and `.mts` files are not affected. (`require` of any file in such a package fails too, which depends on the requiring file and is not modeled.) Not modeled: simdjson's limits (nesting depth, file size), and its check for an unbalanced document, which only matters when the byte after the file is `}`.
- Node decides by the file's real path: through a symbolic link, the extension and the nearest `package.json` of the file it points to count.
- Otherwise Node's syntax detection decides: the file is an ES module if it has an `import` or `export` statement that type stripping keeps, `import.meta`, a top-level `await`, or a top-level `let`, `const` or `class` named `require`, `module`, `exports`, `__filename` or `__dirname`; else it is CommonJS. Type-only statements do not count: `import type`, `import type x = require("..")`, `import type x = A.B`, `export type`, `export interface`, `export declare` and an exported namespace that holds only types (`export namespace N { export type T = number }`) are erased first (`import { type X } from ".."` is kept, as `import {} from ".."`).
- Node strips one byte order mark before it reads a hashbang, so a file may start with both.

An ES module is strict mode code throughout, and its top-level function declarations are lexical, like `let`. A CommonJS file is the body of a function: it is sloppy mode code, except under a `"use strict"` directive at the start of the file or of a function, and in classes (their names included); and its top-level function declarations are `var`-like. Directives are read in the code that V8 runs after type stripping: a `"use strict"` after statements that stripping erases (`type`, `interface`, `declare`, `import type`, `export type`, an overload signature, a namespace of types) is at the start, and so is one written `"use strict" as any`, `"use strict" satisfies string`, `"use strict"!` or `"use strict"<T>`, since only whitespace is left around the string. Parentheses stay: `("use strict" as any)` is not a directive.

Node's type stripping parses the TypeScript with swc before V8 runs it, and swc has rules of its own:

- It parses a file with an `import` or `export` statement (type-only ones and `import .. = ..` included) as a module, and any other file as a script, `.mts` files included. In a file it parses as a module, it applies the module goal's early errors everywhere, though the stripped file runs as CommonJS: a reserved word cannot be bound, referenced or used as a label; nor can `await` from the first `import` or `export` statement on (swc reads the code before it as a script), except in a `declare` declaration (`declare const await: any`, `declare namespace N { const await: number }`); `eval` and `arguments` cannot be bound or assigned to, and legacy octal escapes (`"\1"`, `"\00"`), decimal literals with a leading zero (`08`) and HTML-like comments (`<!--`, `-->`) are errors. The errors only V8 reports in strict mode code (repeated parameter names, `delete x`, `"\8"`, `"\9"`, `"\08"`) do not apply there.
- It reads a body as strict mode code when its first statement starts with the token `"use strict"`, also when that is not a directive (`"use strict" + ""`), but not for a `"use strict"` after another directive. Such code gets swc's strict mode errors (those above), not V8's.
- It checks the names that TypeScript-only declarations bind, where it reads strict mode code (a module, under such a `"use strict"`, in a class): `declare const eval: any`, `declare function yield(): void`, an overload signature and its parameters, `import { type x as eval } from ".."`, `import type eval = require("..")`, `import type await from ".."`, the parameters of a function type or method signature, a mapped type's key, and a namespace (without `declare`) named with a reserved word or `await`. It does not check the names of type aliases, interfaces, type parameters, enums and `declare namespace`s, nor a type-only import without `as` (`import type { yield } from ".."`), nor an object-pattern shorthand (`var { eval } = obj`), which V8 checks only in its own strict mode code. V8 never sees the erased declarations, so a `"use strict"` that only V8 reads (after an erased statement) does not restrict them.
- It parses an index signature's parameter as a name: `{ [yield: string]: T }` and `{ [await: string]: T }` are errors where it reads strict mode code by a `"use strict"` or in a class, and after a file's first `import` or `export` statement, but not before that statement (`eval` and `arguments` are fine).
- In a function that is not `async`, it parses `await` followed by an operator, `(`, `[` or `.` (`await + 1`, `await(1)`, `await.x`) as an `await` expression or a syntax error, also in sloppy code where `await` is a name. `await` before `,`, `;`, `:`, a closing bracket or a line break is a name, as is `(await) + 1`, and at the top level `await + 1` is fine.
- It rejects legacy octal literals (`010`), `with`, a class expression named `await` and, as TypeScript does, an `override` member in a class without `extends`, a parameter property in a constructor without a body, and an abstract property or method in a class that is not abstract (an abstract `accessor` field is fine), in any code.
- It erases abstract members, overloads, and `declare` fields whole, with their decorators and modifiers: `abstract accessor x: number` and `@dec abstract m(): void` in an abstract class, and `@dec m(): void` before `m() {}`, run. It accepts some modifier orders TypeScript refuses: `static abstract` (except on a member named `constructor`), `private abstract` and `abstract async`, but not `abstract private` or `async abstract`; and an abstract method with a private name (`abstract #m(): void`, also in a class that is not abstract), but not an abstract field or `accessor` field with one.

Zoni reports these early errors as `ZT0001`, in every function of the file, not only native ones:

- in strict mode code, two parameters with the same name; in any code, also for an arrow function, a method, or a parameter list with a default, destructuring or rest parameter (`f(x: number, x = 1)`). In sloppy mode code `f(x: number, x: number)` is valid, and the last `x` wins;
- a `"use strict"` directive in a function with a default, destructuring or rest parameter;
- in a native function, a name declared twice with `let` or `const` in one block or one `for` head, or with `let`/`const` and with `var` in one block;
- at the top level, a name declared twice among `let`, `const`, `class` and imports, or declared with one of those and with `var`, where a `var` anywhere outside nested functions counts (`let a = 1` and `{ var a = 2 }`). In an ES module a function declaration counts like `let` (`function g() {}` and `var g = 3`, or two `function g`); in CommonJS like `var`;
- in CommonJS, a top-level `let`, `const` or `class` named like a parameter of the module wrapper (`const require = 1` in a `.cts` file), or an `import`, `export` or `import.meta` (in a `.cts` file or under `"type": "commonjs"`);
- in an ES module, a name exported twice (`export const a = 1` and `export { a }`, or two `export default`);
- in strict mode code or in a file that swc parses as a module (see above), a binding, reference or label named `implements`, `interface`, `let`, `package`, `private`, `protected`, `public`, `static` or `yield`, and a binding of or assignment to `eval` or `arguments`; in an ES module or a file with an `import` or `export` statement, also `await`; in any code, a `let`, `const` or `class` named `let`; and anywhere, a class (declaration or expression, at any depth) named with one of those words, `eval` or `arguments`, since a class is strict mode code;
- a legacy octal literal (`010`) anywhere; a decimal literal with a leading zero (`08`, `09.5`) or a legacy octal escape (`"\1"`, `"\00"`) in strict mode code or a file swc parses as a module; `"\8"`, `"\9"`, `"\08"` and `delete` of a name (`delete x`, `delete (x as any)`) where V8 runs strict mode code;
- an HTML-like comment (`<!--`, `-->`) in an ES module or a file with an `import` or `export` statement;
- `with`, a class expression named `await`, `override` in a class without `extends`, a parameter property in a constructor without a body, and an abstract property or method in a class that is not abstract;
- a reserved word as an index signature's parameter, and `await` followed by an operator in a function, where swc refuses them (see above);
- a file whose nearest `package.json` Node refuses (see above).

Type stripping refuses TypeScript that does not erase to JavaScript, and V8 cannot run some syntax that stripping keeps. `zoni check` and the commands that compile report these as `ZT0001` too (`zoni analyze` does not: projects compile such code with `tsc`): an enum (not `declare`), a namespace that holds values, the `module` keyword for a namespace (`module N {}`, also `declare module M {}` and `export module N {}`; `declare module "m" {}` with a string name is fine), `import x = require("..")` or `import x = A.B` without `type`, `export = x`, a parameter property (`constructor(public x: number)`), an angle-bracket type assertion (`<number>x`), a decorator, an `accessor` field, and, in an ES module, `export { T }` of a name the stripped module does not declare as a value (a type alias, an interface, a `declare` declaration, a type-only import; `export type { T }` is fine). In CommonJS any `export` that stripping keeps is already an error.

Function overloads, `var` declared twice, and shadowing in an inner block or a loop body are valid and accepted (`tests/conformance/ts_early_ok.ts`). Inside a native function, `var` is not supported (`ZT0101`), also where it repeats a `var` or a parameter, which is valid JavaScript (`tests/reject/var_redeclared.ts`). These are targeted checks, not the full set of ECMAScript early errors: the rest are reported only where the parser reports them (`tests/reject/early_*.ts`). Known gaps, where Zoni accepts a file Node refuses: a name declared twice in a block (`function g() { let x = 1; let x = 2 }`), or a `catch` parameter redeclared, outside native functions; `export as namespace Foo` (stripping keeps it in Node 26.8, and V8 then fails on `export`); `arguments` in a class field initializer or a static block (`class A { x = arguments }`); an object literal with two `__proto__: ..` properties; a function declaration as the body of an `if` (`if (x) function g() {}`, which swc refuses in any code); a labelled function declaration (`l: function g() {}`) in a file swc parses as a module or as strict mode code; an initializer in a `for (var i = 0 in o)` head in swc's strict mode code; `await` followed on the next line by an operator in a function (`await` then `* 2`); `await` as an arrow function's parameter in a function that is not `async` (`(await => 1)`); `await + 1` in a class static block; `static constructor() {}`; and the strict mode and swc-only errors not listed above. Zoni parses with oxc, so it would also refuse TypeScript that oxc's parser refuses and swc accepts; it makes an exception for the cases found so far, and accepts them: `import type X = A.B` (oxc: "An import alias cannot use 'import type'"), a reserved word in a type-only import without `as` (`import type { yield } from ".."`), a decorator on an overload, an abstract method or a constructor overload, `static abstract` (not on a constructor), `private abstract` and `abstract async` members, an abstract method with a private name, and a generator overload or ambient generator (`function* g(): T;`, `declare function* g(): T`). `tests/commonjs/` has files of each module kind that are accepted and agree with Node, and files that Node and Zoni both reject, one for each rule above.

## Boundary

The standalone executable receives a `Uint8Array` as a borrowed byte view that stays attached, and that nothing but the call changes, for the duration of the call. This assumption appears in every evidence report. Resource exhaustion (deep recursion) is a trap in Zoni and a `RangeError` in JavaScript. Differential tests treat the two as equivalent.
