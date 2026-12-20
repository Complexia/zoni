# TypeScript compatibility scoreboard

Which TypeScript constructs keep real functions out of the native subset, measured on a pinned corpus of open-source projects. The point is to choose compatibility work by evidence. The experiment and what it suggests are in [JOURNAL.md](JOURNAL.md) (E22).

## How these numbers were made

- **Zoni:** commit `fda4383` (branch `analyze`, the commit that added `zoni analyze`). The obligation counts come from `9fa193d`, which changes only how proofs are reported.
- **Corpus:** [`corpus/corpus.toml`](../corpus/corpus.toml), fetched with `corpus/fetch.sh`. Third-party source is not in this repository.
- **Tools:** clang 22.1.8 for `--build`, and Z3 5.5.0 for `--prove` (`ZONI_Z3`).
- **Command:**

  ```sh
  ZONI_Z3=/path/to/z3 corpus/analyze.sh --build --prove
  ```

  [`corpus/README.md`](../corpus/README.md) explains how to reproduce it. Two runs gave byte-identical JSON. The blocker sections are identical with and without `--build --prove`.

| Project | Kind | Pin (tag, commit) | License | Analyzed |
| --- | --- | --- | --- | --- |
| [date-fns](https://github.com/date-fns/date-fns) | date utilities | `v4.4.0` `cd53d2538cfa318404eff7ade6449b49bf34562e` | MIT | `pkgs/core/src` |
| [zod](https://github.com/colinhacks/zod) | schema validation | `v4.6.7` `b500a2ee95134f81d74da7911d7378dd2853d042` | MIT | `packages/zod/src` |
| [hono](https://github.com/honojs/hono) | web framework (with JSX) | `v5.0.3` `046600606d8022e313104beba4afcc04a25ec2d3` | MIT | `src` |
| [@msgpack/msgpack](https://github.com/msgpack/msgpack-javascript) | binary serialization | `v3.1.3` `77ed8ac348d14ed9aba3f8b8f1add3213a921e37` | ISC | `src` |
| [protobuf-ts](https://github.com/timostamm/protobuf-ts) runtime | binary serialization | `v2.11.1` `3f14440c5e52dd8223ac1919ad7f44e31432c667` | Apache-2.0 (`goog-varint.ts`: BSD-3-Clause) | `packages/runtime/src` |
| [fflate](https://github.com/101arrowz/fflate) | compression | `v0.8.4` `f64ca79db88dbb021bd9f16191dbe212ed66515d` | MIT | `src` |
| [uuid](https://github.com/uuidjs/uuid) | small utility | `v14.0.3` `993ff7b64a289ef7f921ccafc8bb98ef9461d214` | MIT | `src` |
| [jsonc-parser](https://github.com/microsoft/node-jsonc-parser) | parser (scanner and parser for JSON with comments) | `v3.3.1` `3c9b4203d663061d87d4d34dd0004690aef94db5` | MIT | `src` |
| [noble-hashes](https://github.com/paulmillr/noble-hashes) | cryptographic hashes | `2.5.1` `46049eca89d373665b062ff5f28801736aa0d29c` | MIT | `src` |

Each license was read from the license file in the clone (`license_file` in `corpus.toml`). `fetch.sh` checks that the file exists. protobuf-ts's `package.json` declares `(Apache-2.0 AND BSD-3-Clause)`, and `goog-varint.ts` carries Google's BSD notice.

## What is counted

`zoni analyze` checks every function-like declaration as if it began with `"use native"`. It does not change the files.

**Candidates**
- top-level function declarations, exported or not, including `export default`;
- arrow functions and function expressions bound to a top-level `const`;
- class methods, getters and setters.

Constructors are counted but not analyzed (117 here). Overload signatures and other bodiless declarations are not candidates.

**Skipped files** (each has a flag to include it)
- `node_modules`;
- declaration files (`.d.ts`);
- tests and fixtures: `*.test.ts`, `*.spec.ts`, `test.ts`, and directories such as `test`, `tests`, `__tests__` and `fixtures`;
- `dist` and `coverage`.

This corpus had 366 test files, 8 test or fixture directories and 1 declaration file skipped. All 1623 analyzed files parse.

**Stages**, each a subset of the one before:

| Stage | Meaning |
| --- | --- |
| eligible | The native checker accepts the function, and every candidate it calls |
| lowered | Translated to Core by the normal checker, the same path as `zoni check` and `zoni build` |
| compiled | The Core checker accepts it, before and after number lowering |
| built | The C backend's output compiles (`clang -O2 -c`), with `--build` |
| verified | The function has a `requires` or `ensures` contract and `zoni prove` proves every obligation, with `--prove`. Without `--prove` this is "not attempted", never passing |

**Blocker columns** (one row per reason)

| Column | Meaning |
| --- | --- |
| blocks | Functions with this reason in their own code or in a candidate they call |
| own | Functions with it in their own code |
| only | Functions for which it is the only reason: supporting it would make them eligible, unless that uncovers more |
| clean | Of `only`, the functions where no use of a rejected binding was skipped. These are the least likely to uncover more |

**Reasons** are finer than diagnostic codes. ZT0101 alone covers almost every construct, so a reason names the construct: `the type \`string\``, `` `this` ``, an imported name, a missing return type annotation. "Most common instances" lists the names or types involved.

## Results

**36 of 3138 functions (1.1%) are eligible.** All 36 also lower, compile and build.

With `--prove`, Z3 proves every obligation of all 36, but none of them has an obligation. They are f64 or boolean code with no trap sites and no contracts, so the proofs are vacuous and are not counted as evidence. No function in the corpus has a contract, so **verified is 0**.

Eligible functions by project:

| Project | Eligible functions |
| --- | --- |
| noble-hashes | 28: 32-bit and 64-bit rotate, shift and add helpers (`rotr`, `rotl`, `add3L`, `shrSH`, …), the SHA-2 `Chi`/`Maj`, the MD5 round functions, `byteSwap`, `asciiToBase16`, and two empty methods |
| date-fns | 7: date-validation predicates (`isLeapYearIndex`, `validateTime`, …) and one locale helper |
| hono | 1: `isWhitespace` |

They are 19 arrow functions, 15 function declarations and 2 methods.

| Project | Files | Functions | Eligible | Lowered | Compiled | Built | Verified | Constructors (not analyzed) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `date-fns/pkgs/core/src` | 1235 | 735 | 7 (1.0%) | 7 | 7 | 7 | 0 | 2 |
| `zod/packages/zod/src` | 134 | 1103 | 0 (0.0%) | 0 | 0 | 0 | 0 | 14 |
| `hono/src` | 156 | 563 | 1 (0.2%) | 1 | 1 | 1 | 0 | 32 |
| `msgpack/src` | 17 | 114 | 0 (0.0%) | 0 | 0 | 0 | 0 | 6 |
| `protobuf-ts/packages/runtime/src` | 29 | 141 | 0 (0.0%) | 0 | 0 | 0 | 0 | 9 |
| `fflate/src` | 3 | 115 | 0 (0.0%) | 0 | 0 | 0 | 0 | 23 |
| `uuid/src` | 24 | 42 | 0 (0.0%) | 0 | 0 | 0 | 0 | 0 |
| `jsonc-parser/src` | 6 | 29 | 0 (0.0%) | 0 | 0 | 0 | 0 | 0 |
| `noble-hashes/src` | 19 | 296 | 28 (9.5%) | 28 | 28 | 28 | 0 | 31 |
| **Total** | 1623 | 3138 | 36 (1.1%) | 36 | 36 | 36 | 0 | 117 |

### Most common blockers per project

Functions whose own code has the blocker.

| Project | Top five |
| --- | --- |
| `date-fns` | a function typed by its variable (`const f: T = (x) => …`) (272); an imported type (221); an optional parameter (205); a module-level variable or constant (202); a generic function (188) |
| `zod` | an optional parameter (350); a union type other than `number \| undefined` (320); `new` (307); an interface type (295); an object literal (260) |
| `hono` | the type `string` (191); a closure (159); an imported type (139); a string (130); a union type other than `number \| undefined` (106) |
| `msgpack` | `this` (71); assigning to a property (`o.x = …`) (42); a missing return type annotation (39); `new` (34); `throw` (20) |
| `protobuf-ts` | an imported type (67); `this` (43); `new` (39); `switch` (26); a union type other than `number \| undefined` (26) |
| `fflate` | a missing return type annotation (109); an optional parameter (48); `this` (30); assigning to a property (`o.x = …`) (26); `new` (24) |
| `uuid` | a missing return type annotation (28); an imported type (12); assigning to an element (`a[i] = …`) (11); `new` (10); an optional parameter (10) |
| `jsonc-parser` | the type `string` (19); an imported type (18); a string (8); an array literal (7); an array type (6) |
| `noble-hashes` | `this` (95); `new` (74); assigning to an element (`a[i] = …`) (64); assigning to a property (`o.x = …`) (59); `Uint8Array<…>` with type arguments (56) |

### Top blockers

Ranked by functions blocked. These are the top 25 of the 130 reasons seen. All of them are in the [full ranking](#all-blockers-ranked) below.

| # | Code | Reason | Blocks | Own | Only | Clean | Most common instances |
| ---: | --- | --- | ---: | ---: | ---: | ---: | --- |
| 1 | ZT0101 | an optional parameter | 775 | 769 | 0 | 0 |  |
| 2 | ZT0101 | a union type other than `number \| undefined` | 673 | 652 | 6 | 0 | string \| undefined (22), string \| null (12), string \| core.$ZodCheckNumberFormatParams (10) |
| 3 | ZT0101 | `new` | 636 | 612 | 1 | 0 | Error (127), Class (82), Uint8Array (54) |
| 4 | ZT0101 | an imported type | 627 | 626 | 14 | 0 | DateArg (99), Doc (51), ParseInput (42) |
| 5 | ZT0101 | a generic function | 557 | 557 | 0 | 0 |  |
| 6 | ZT0101 | the type `string` | 512 | 511 | 28 | 0 |  |
| 7 | ZT0102 | a missing return type annotation | 498 | 495 | 20 | 20 |  |
| 8 | ZT0101 | a type parameter | 468 | 468 | 1 | 0 | T (223), ResultDate (105), DateType (58) |
| 9 | ZT0201 | a module-level variable or constant | 443 | 438 | 3 | 3 | formatRelativeLocale (85), formatDistanceLocale (76), accusativeWeekdays (18) |
| 10 | ZT0101 | an interface type | 431 | 431 | 1 | 0 | CompileContext (44), ParsePayload (20), ZodMiniObject (11) |
| 11 | ZT0102 | a function typed by its variable (`const f: T = (x) => …`) | 426 | 426 | 85 | 2 |  |
| 12 | ZT0101 | a string | 408 | 404 | 0 | 0 |  |
| 13 | ZT0101 | a closure | 399 | 399 | 0 | 0 |  |
| 14 | ZT0101 | an object literal | 399 | 393 | 0 | 0 |  |
| 15 | ZT0101 | `this` | 358 | 358 | 13 | 11 |  |
| 16 | ZT0101 | assigning to a property (`o.x = …`) | 313 | 297 | 4 | 4 |  |
| 17 | ZT0101 | `throw` | 267 | 236 | 0 | 0 |  |
| 18 | ZT0101 | a type alias | 260 | 255 | 3 | 0 | ArgonOpts (11), FlateCallback (9), NodeObject (9) |
| 19 | ZT0101 | optional chaining (`?.`) | 258 | 253 | 0 | 0 |  |
| 20 | ZT0101 | a namespaced type (`ns.T`) | 254 | 254 | 7 | 0 | util.SchemaClass (81), errorUtil.ErrMessage (51), schemas.$ZodObject (11) |
| 21 | ZT0101 | assigning to an element (`a[i] = …`) | 200 | 197 | 5 | 5 |  |
| 22 | ZT0101 | destructuring | 197 | 195 | 1 | 0 |  |
| 23 | ZT0103 | `let` without an initializer | 179 | 178 | 1 | 0 |  |
| 24 | ZT0201 | an imported name | 178 | 178 | 22 | 12 | INVALID (26), getDefaultOptions (15), numericPatterns (15) |
| 25 | ZT0101 | an array literal | 169 | 166 | 0 | 0 |  |

### Quick wins: functions a single reason alone blocks

These are the reasons with a nonzero `clean` count, sorted by it. `clean` is the stricter count: the function had no skipped uses of rejected bindings.

| Clean | Only | Code | Reason | Examples |
| ---: | ---: | --- | --- | --- |
| 20 | 20 | ZT0102 | a missing return type annotation | fflate `bits`, `bits16`, `shft`, `b2`, `b4`; uuid `safeAdd`, `bitRotateLeft`, `ROTL` |
| 12 | 22 | ZT0201 | an imported name | date-fns `hoursToMilliseconds` and 10 more unit conversions, each using one imported numeric constant (`millisecondsInHour`, …) |
| 11 | 13 | ZT0101 | `` `this` `` | methods and getters whose only reported problem is `this` (calls on `this` stop at `this`): zod `ZodType.isOptional`, msgpack `Encoder.encodeNumber`, protobuf-ts `PbLong.isNegative` |
| 5 | 5 | ZT0101 | assigning to an element (`a[i] = …`) | noble-hashes `roundClean` methods and `wipeScratch` |
| 4 | 4 | ZT0101 | the `**` operator | noble-hashes `fromNumH`, `add3H`, `add4H`, `add5H` (`2 ** 32`) |
| 4 | 4 | ZT0101 | assigning to a property (`o.x = …`) | |
| 4 | 4 | ZT0101 | an assignment used as a value | |
| 3 | 3 | ZT0201 | a module-level enum | jsonc-parser's `CharacterCodes`, `ParseErrorCode` |
| 3 | 3 | ZT0201 | a module-level variable or constant | |
| 2 | 85 | ZT0102 | a function typed by its variable (`const f: T = (x) => …`) | date-fns locale formatters. 83 of the 85 skip uses of their untyped parameters, so more may be hiding |
| 1 | 1 | ZT0101 | `null` | |
| 1 | 1 | ZT0301 | a number operation on number \| undefined | |

### Roadmap

A greedy order: at each step, support the reason that makes the most remaining functions eligible, breaking ties by the most functions blocked. "Unlocked" is optimistic. "Of which clean" counts the functions with no skipped uses.

| Step | Support | Unlocked | Of which clean | Eligible after |
| ---: | --- | ---: | ---: | ---: |
| 1 | a function typed by its variable (`const f: T = (x) => …`) (ZT0102) | 85 | 2 | 121 (3.9%) |
| 2 | a module-level variable or constant (ZT0201) | 89 | 61 | 210 (6.7%) |
| 3 | the type `string` (ZT0101) | 38 | 3 | 248 (7.9%) |
| 4 | a missing return type annotation (ZT0102) | 39 | 30 | 287 (9.1%) |
| 5 | `this` (ZT0101) | 60 | 55 | 347 (11.1%) |
| 6 | assigning to a property (`o.x = …`) (ZT0101) | 61 | 38 | 408 (13.0%) |
| 7 | a closure (ZT0101) | 39 | 30 | 447 (14.2%) |
| 8 | an imported type (ZT0101) | 35 | 9 | 482 (15.4%) |
| 9 | a string (ZT0101) | 45 | 22 | 527 (16.8%) |
| 10 | `switch` (ZT0101) | 39 | 2 | 566 (18.0%) |
| 11 | an imported name (ZT0201) | 50 | 16 | 616 (19.6%) |
| 12 | a union type other than `number \| undefined` (ZT0101) | 27 | 7 | 643 (20.5%) |
| 13 | an interface type (ZT0101) | 30 | 12 | 673 (21.4%) |
| 14 | an optional parameter (ZT0101) | 130 | 114 | 803 (25.6%) |
| 15 | an intersection type (ZT0101) | 53 | 0 | 856 (27.3%) |

### By diagnostic code

| Code | Blocks | Only |
| --- | ---: | ---: |
| ZT0101 (construct outside the subset) | 2867 | 1674 |
| ZT0102 (missing type annotation) | 924 | 105 |
| ZT0201 (unknown name) | 689 | 28 |
| ZT0103 (`let` without initializer) | 179 | 1 |
| ZT0105 (loose equality) | 10 | 0 |
| ZT0301 (type mismatch) | 5 | 1 |

### How many reasons block a function

| Distinct reasons | 1 | 2 | 3 | 4 | 5 or more |
| --- | ---: | ---: | ---: | ---: | ---: |
| Functions | 272 | 667 | 493 | 637 | 1033 |

No function is blocked only through a function it calls. Calls mostly cross files, and an import is a blocker of its own.


## Caveats

- **"Only" and the roadmap are upper bounds.** The checker stops at the first problem within one expression, and it does not re-report uses of a rejected binding, such as a parameter of an unsupported type. Supporting a reason can therefore uncover blockers that were never seen. `clean` removes functions with skipped uses. It cannot see problems hidden inside a failed expression: in `s.length + "x"`, only the first is reported.
- **Types are classified by syntax, not by a type checker.** Zoni does not run `tsc`. An "imported type" may be an alias of `number`. A type is named an interface, alias, enum or class only when it is declared in the same file.
- **Analysis is per file.** A call to an imported function or a use of an imported constant counts as a blocker (`an imported name`). Cross-module native compilation would remove it. It blocks 178 functions, 22 of them alone.
- **Some function-like code is not counted:** constructors, object-literal methods, class-property arrows, functions nested in functions or namespaces, and `let`/`var` bindings. Nested functions show up as `a closure` or `a nested function` in their parents.
- **Eligibility is transitive.** A function that calls an ineligible candidate in the same file is not eligible, and it inherits that callee's reasons in `blocks` and `only`.
- **The corpus is small and skewed.** Nine projects and 3138 functions. date-fns and zod contribute 59% of the functions, and noble-hashes provides 28 of the 36 eligible ones. A different corpus will rank things differently.
- **No function has a contract,** so "verified" measures nothing here yet. The proofs of the 36 compiled functions had no obligations.

## All blockers, ranked

| # | Code | Reason | Blocks | Own | Only | Clean | Most common instances |
| ---: | --- | --- | ---: | ---: | ---: | ---: | --- |
| 1 | ZT0101 | an optional parameter | 775 | 769 | 0 | 0 |  |
| 2 | ZT0101 | a union type other than `number \| undefined` | 673 | 652 | 6 | 0 | string \| undefined (22), string \| null (12), string \| core.$ZodCheckNumberFormatParams (10) |
| 3 | ZT0101 | `new` | 636 | 612 | 1 | 0 | Error (127), Class (82), Uint8Array (54) |
| 4 | ZT0101 | an imported type | 627 | 626 | 14 | 0 | DateArg (99), Doc (51), ParseInput (42) |
| 5 | ZT0101 | a generic function | 557 | 557 | 0 | 0 |  |
| 6 | ZT0101 | the type `string` | 512 | 511 | 28 | 0 |  |
| 7 | ZT0102 | a missing return type annotation | 498 | 495 | 20 | 20 |  |
| 8 | ZT0101 | a type parameter | 468 | 468 | 1 | 0 | T (223), ResultDate (105), DateType (58) |
| 9 | ZT0201 | a module-level variable or constant | 443 | 438 | 3 | 3 | formatRelativeLocale (85), formatDistanceLocale (76), accusativeWeekdays (18) |
| 10 | ZT0101 | an interface type | 431 | 431 | 1 | 0 | CompileContext (44), ParsePayload (20), ZodMiniObject (11) |
| 11 | ZT0102 | a function typed by its variable (`const f: T = (x) => …`) | 426 | 426 | 85 | 2 |  |
| 12 | ZT0101 | a string | 408 | 404 | 0 | 0 |  |
| 13 | ZT0101 | a closure | 399 | 399 | 0 | 0 |  |
| 14 | ZT0101 | an object literal | 399 | 393 | 0 | 0 |  |
| 15 | ZT0101 | `this` | 358 | 358 | 13 | 11 |  |
| 16 | ZT0101 | assigning to a property (`o.x = …`) | 313 | 297 | 4 | 4 |  |
| 17 | ZT0101 | `throw` | 267 | 236 | 0 | 0 |  |
| 18 | ZT0101 | a type alias | 260 | 255 | 3 | 0 | ArgonOpts (11), FlateCallback (9), NodeObject (9) |
| 19 | ZT0101 | optional chaining (`?.`) | 258 | 253 | 0 | 0 |  |
| 20 | ZT0101 | a namespaced type (`ns.T`) | 254 | 254 | 7 | 0 | util.SchemaClass (81), errorUtil.ErrMessage (51), schemas.$ZodObject (11) |
| 21 | ZT0101 | assigning to an element (`a[i] = …`) | 200 | 197 | 5 | 5 |  |
| 22 | ZT0101 | destructuring | 197 | 195 | 1 | 0 |  |
| 23 | ZT0103 | `let` without an initializer | 179 | 178 | 1 | 0 |  |
| 24 | ZT0201 | an imported name | 178 | 178 | 22 | 12 | INVALID (26), getDefaultOptions (15), numericPatterns (15) |
| 25 | ZT0101 | an array literal | 169 | 166 | 0 | 0 |  |
| 26 | ZT0101 | `for...of` | 144 | 142 | 0 | 0 |  |
| 27 | ZT0101 | an array type | 123 | 123 | 3 | 0 | string[] (18), number[] (11), Child[] (7) |
| 28 | ZT0101 | `switch` | 123 | 122 | 0 | 0 |  |
| 29 | ZT0101 | a function type | 110 | 110 | 3 | 0 |  |
| 30 | ZT0101 | a default parameter | 109 | 107 | 0 | 0 |  |
| 31 | ZT0101 | an object type literal | 109 | 109 | 0 | 0 |  |
| 32 | ZT0101 | an intersection type | 107 | 107 | 16 | 0 | DateArg<Date> & {} (97), M & Record<Exclude<keyof M, keyof T["shape"]>, … (2), { enc?: Enc; } & core.$ZodStringFormatParams (2) |
| 33 | ZT0101 | a template string | 101 | 101 | 0 | 0 |  |
| 34 | ZT0101 | `try` | 98 | 97 | 0 | 0 |  |
| 35 | ZT0101 | the type `any` | 89 | 89 | 1 | 0 |  |
| 36 | ZT0101 | the type `unknown` | 78 | 75 | 8 | 0 |  |
| 37 | ZT0101 | a class type | 76 | 76 | 0 | 0 | ZodObject (9), ZodEffects (5), Hono (3) |
| 38 | ZT0101 | a nested function | 76 | 76 | 0 | 0 |  |
| 39 | ZT0101 | `Uint8Array<…>` with type arguments | 67 | 66 | 0 | 0 | Uint8Array<ArrayBuffer> (65), Uint8Array<ArrayBufferLike> (1) |
| 40 | ZT0101 | a `Promise` | 67 | 67 | 0 | 0 |  |
| 41 | ZT0101 | an async function | 64 | 64 | 0 | 0 |  |
| 42 | ZT0101 | `null` | 59 | 58 | 1 | 1 |  |
| 43 | ZT0101 | a regular expression literal | 55 | 55 | 0 | 0 |  |
| 44 | ZT0101 | a utility type (`Record`, `Partial`, …) | 54 | 54 | 0 | 0 | Record (25), Partial (16), Readonly (4) |
| 45 | ZT0101 | `await` | 51 | 51 | 0 | 0 |  |
| 46 | ZT0101 | a global or undeclared type | 48 | 48 | 0 | 0 | Response (11), PropertyKey (9), Request (6) |
| 47 | ZT0101 | a type predicate (`x is T`) | 42 | 39 | 0 | 0 |  |
| 48 | ZT0101 | a typed array other than `Uint8Array` | 39 | 39 | 0 | 0 | Int32Array (25), Uint32Array (15), Uint16Array (4) |
| 49 | ZT0101 | `for...in` | 31 | 31 | 0 | 0 |  |
| 50 | ZT0101 | `++`/`--` used as a value | 29 | 27 | 0 | 0 |  |
| 51 | ZT0101 | a private field (`#x`) | 27 | 27 | 0 | 0 |  |
| 52 | ZT0101 | a spread argument | 27 | 27 | 0 | 0 |  |
| 53 | ZT0101 | a tuple type | 27 | 27 | 0 | 0 | [DateType, ParseFlags] (2), [RegExp, ReplacementMap, ReplacementMap] (1), [SecureHeadersCallback \| undefined, string \| st… (1) |
| 54 | ZT0101 | a rest parameter | 26 | 26 | 1 | 0 |  |
| 55 | ZT0101 | a literal type | 26 | 1 | 0 | 0 | 1 (1) |
| 56 | ZT0201 | the global `Error` | 26 | 1 | 0 | 0 | Error.captureStackTrace (1) |
| 57 | ZT0101 | the type `bigint` | 25 | 25 | 3 | 0 |  |
| 58 | ZT0101 | an assignment used as a value | 24 | 24 | 4 | 4 |  |
| 59 | ZT0101 | `ArrayBuffer`, `DataView`, `ArrayLike` or `Buffer` | 23 | 23 | 4 | 0 | DataView (13), ArrayBuffer (3), ArrayBufferLike (3) |
| 60 | ZT0101 | the type `object` | 22 | 22 | 0 | 0 |  |
| 61 | ZT0101 | a destructuring parameter | 21 | 21 | 0 | 0 |  |
| 62 | ZT0101 | the type `this` | 20 | 20 | 0 | 0 |  |
| 63 | ZT0101 | a `RegExp` type | 19 | 19 | 1 | 0 | RegExp (19) |
| 64 | ZT0101 | a union of literal types | 19 | 19 | 0 | 0 | "min" \| "max" (2), "optin" \| "optout" (2), 0 \| 1 (2) |
| 65 | ZT0101 | a computed type (indexed, conditional, mapped or `infer`) | 16 | 16 | 0 | 0 | indexed (12), conditional (3), mapped (1) |
| 66 | ZT0101 | updating a property (`o.x++`) | 14 | 14 | 0 | 0 |  |
| 67 | ZT0201 | the global `Date` | 12 | 11 | 0 | 0 | Date.now (9), Date (2) |
| 68 | ZT0101 | an iterator or generator type | 11 | 11 | 2 | 0 | AsyncIterable (6), AsyncGenerator (5), Generator (3) |
| 69 | ZT0201 | the global `globalThis` | 11 | 8 | 0 | 0 | globalThis (6), globalThis.BigInt (1), globalThis.caches (1) |
| 70 | ZT0101 | `super` | 10 | 10 | 0 | 0 |  |
| 71 | ZT0101 | a `Map` or `Set` | 10 | 10 | 0 | 0 | Set (6), Map (4), WeakMap (1) |
| 72 | ZT0105 | loose equality (`==`, `!=`) | 10 | 9 | 0 | 0 |  |
| 73 | ZT0101 | the type `Date` | 9 | 9 | 1 | 0 |  |
| 74 | ZT0101 | the type `never` | 9 | 7 | 0 | 0 |  |
| 75 | ZT0101 | the `**` operator | 8 | 6 | 4 | 4 |  |
| 76 | ZT0101 | assigning to a private field | 8 | 8 | 0 | 0 |  |
| 77 | ZT0101 | calling a value that is not a function name | 8 | 8 | 0 | 0 | a computed member (`o[k]`) (4), another expression (3), a private field (`#x`) (1) |
| 78 | ZT0101 | using a function as a value | 8 | 8 | 0 | 0 |  |
| 79 | ZT0201 | an undeclared name | 7 | 7 | 0 | 0 | scanNext (2), Definition (1), Temporal (1) |
| 80 | ZT0201 | the global `crypto` | 7 | 7 | 0 | 0 | crypto.subtle (4), crypto (2), crypto.randomUUID (1) |
| 81 | ZT0101 | a `keyof` type | 6 | 6 | 0 | 0 | keyof ValidationTargets (3), keyof Tense (2), keyof Plural (1) |
| 82 | ZT0101 | a property of Uint8Array | 6 | 5 | 0 | 0 | byteOffset (3), byteLength (2), buffer (1) |
| 83 | ZT0101 | updating an element (`a[i]++`) | 6 | 6 | 0 | 0 |  |
| 84 | ZT0201 | the global `Boolean` | 6 | 6 | 0 | 0 | Boolean (6) |
| 85 | ZT0101 | a `Math` function other than floor, trunc, abs, min and max | 5 | 5 | 1 | 0 | Math.ceil (2), Math.imul (1), Math.pow (1) |
| 86 | ZT0201 | the global `Uint8Array` | 5 | 5 | 0 | 0 | Uint8Array.of (3), Uint8Array.prototype (2) |
| 87 | ZT0201 | a module-level enum | 4 | 4 | 3 | 3 | CharacterCodes._0 (1), CharacterCodes.lineFeed (1), CharacterCodes.space (1) |
| 88 | ZT0101 | `yield` | 4 | 4 | 0 | 0 |  |
| 89 | ZT0101 | a `typeof` type | 4 | 2 | 0 | 0 | typeof crypto.subtle (1), typeof schemas.$ZodCustomStringFormat (1) |
| 90 | ZT0101 | a destructuring assignment | 4 | 4 | 0 | 0 |  |
| 91 | ZT0101 | a labeled statement | 4 | 4 | 0 | 0 |  |
| 92 | ZT0101 | a local type declaration | 4 | 4 | 0 | 0 |  |
| 93 | ZT0101 | the `typeof` operator | 4 | 4 | 0 | 0 |  |
| 94 | ZT0201 | the global `isNaN` | 4 | 4 | 0 | 0 | isNaN (4) |
| 95 | ZT0101 | a BigInt | 3 | 3 | 0 | 0 |  |
| 96 | ZT0101 | a labeled `continue` | 3 | 3 | 0 | 0 |  |
| 97 | ZT0201 | the global `Number` | 3 | 3 | 0 | 0 | Number.isSafeInteger (2), Number (1) |
| 98 | ZT0101 | a generator function | 2 | 2 | 0 | 0 |  |
| 99 | ZT0101 | a method call on Uint8Array | 2 | 2 | 0 | 0 | set (1), toHex (1) |
| 100 | ZT0101 | an `Error` type | 2 | 2 | 0 | 0 | Error (2) |
| 101 | ZT0101 | assigning to something other than a local variable | 2 | 2 | 0 | 0 |  |
| 102 | ZT0101 | the comma operator | 2 | 2 | 0 | 0 |  |
| 103 | ZT0201 | a module-level class | 2 | 2 | 0 | 0 | ZodAny.create (1), _BLAKE2s.prototype (1) |
| 104 | ZT0201 | the global `Array` | 2 | 2 | 0 | 0 | Array.isArray (2) |
| 105 | ZT0201 | the global `BigInt` | 2 | 2 | 0 | 0 | BigInt (2) |
| 106 | ZT0201 | the global `Buffer` | 2 | 2 | 0 | 0 | Buffer.from (2) |
| 107 | ZT0201 | the global `Function` | 2 | 2 | 0 | 0 | Function (2) |
| 108 | ZT0201 | the global `Map` | 2 | 2 | 0 | 0 | Map (2) |
| 109 | ZT0201 | the global `Set` | 2 | 2 | 0 | 0 | Set (2) |
| 110 | ZT0201 | the global `URL` | 2 | 2 | 0 | 0 | URL (2) |
| 111 | ZT0201 | the global `document` | 2 | 2 | 0 | 0 | document.createDocumentFragment (1), document.head (1) |
| 112 | ZT0201 | the global `navigator` | 2 | 2 | 0 | 0 | navigator (1), navigator.userAgent (1) |
| 113 | ZT0201 | the global `performance` | 2 | 1 | 0 | 0 | performance.now (1) |
| 114 | ZT0301 | a variable initialized with `undefined` needs a type annotation | 2 | 2 | 0 | 0 |  |
| 115 | ZT0301 | a number operation on number \| undefined | 1 | 1 | 1 | 1 |  |
| 116 | ZT0101 | `Math.min`/`Math.max` with other than 2 arguments | 1 | 1 | 0 | 0 | Math.max (1) |
| 117 | ZT0101 | a class expression | 1 | 1 | 0 | 0 |  |
| 118 | ZT0101 | a labeled `break` | 1 | 1 | 0 | 0 |  |
| 119 | ZT0101 | a nested class | 1 | 1 | 0 | 0 |  |
| 120 | ZT0101 | a tagged template | 1 | 1 | 0 | 0 |  |
| 121 | ZT0101 | an enum type | 1 | 1 | 0 | 0 | ParseErrorCode (1) |
| 122 | ZT0101 | the `void` operator | 1 | 1 | 0 | 0 |  |
| 123 | ZT0201 | the global `ArrayBuffer` | 1 | 1 | 0 | 0 | ArrayBuffer.isView (1) |
| 124 | ZT0201 | the global `File` | 1 | 1 | 0 | 0 | File (1) |
| 125 | ZT0201 | the global `Object` | 1 | 1 | 0 | 0 | Object.getPrototypeOf (1), Object.prototype (1) |
| 126 | ZT0201 | the global `Promise` | 1 | 1 | 0 | 0 | Promise (1) |
| 127 | ZT0201 | the global `String` | 1 | 1 | 0 | 0 | String (1) |
| 128 | ZT0201 | the global `Uint32Array` | 1 | 1 | 0 | 0 | Uint32Array.of (1) |
| 129 | ZT0301 | `&&`/`\|\|` on non-boolean values | 1 | 1 | 0 | 0 |  |
| 130 | ZT0301 | `?:` with branches of different types | 1 | 1 | 0 | 0 |  |
