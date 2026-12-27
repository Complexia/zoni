# Diagnostic codes

Every diagnostic has a stable code, a primary location, and optional notes, help and a call path. `zoni check --json` emits one JSON object per line with the fields `severity`, `code`, `message`, `file`, `line`, `column`, `endLine`, `endColumn`, `snippet`, `labels`, `path`, `notes` and `help`.

## TypeScript frontend (`ZT`)

| Code | Meaning |
| --- | --- |
| ZT0001 | TypeScript syntax error, or a JavaScript early error (a `SyntaxError` when the module is loaded): a duplicate parameter, a name declared twice with `let`/`const`/`class`/function/import in one scope, a top-level `var` clashing with one of those, a name exported twice, a reserved word, `eval` or `arguments` bound, referenced, assigned or used as a label, a legacy octal literal or escape, `delete` of a name, an HTML-like comment, or `with`, each where the file's module kind and Node's type stripping make it one (ES module or CommonJS, see TYPESCRIPT_SUBSET.md, "Early errors"); a nearest `package.json` that Node refuses ("Invalid package config"), so it does not load the file; and, for `check` and the commands that compile, a file Node does not strip types from (its real path's extension is not `.ts`, `.mts` or `.cts`) or TypeScript that type stripping refuses (an enum, a namespace with values, `module N {}`, `import x = ..`, `export =`, a parameter property, `<T>x`, a decorator, an `accessor` field, `export { T }` of a type in an ES module) |
| ZT0101 | A construct outside the native subset |
| ZT0102 | Missing type annotation on a parameter, or a missing return type annotation where the return type cannot be inferred within the subset (or depends on itself through calls) |
| ZT0103 | `let`/`const` without an initializer |
| ZT0104 | A native function is declared twice |
| ZT0105 | Loose equality (`==`, `!=`) |
| ZT0106 | Warning: an exported function with a `number \| undefined` (optional or default) parameter, which executables cannot take as an entry point |
| ZT0201 | Unknown name, or a module-level constant the function could read before it is initialized |
| ZT0202 | Call to a function without `"use native"` |
| ZT0203 | Use before declaration (temporal dead zone) |
| ZT0204 | Assignment to a `const` |
| ZT0205 | Wrong number of arguments |
| ZT0301 | Type mismatch in the run-time type model |
| ZT0302 | A value that may be `undefined` where a `number` is required |
| ZT0303 | A function that can fall off its end without returning its declared type |
| ZT0401 | A malformed contract directive: a clause that does not parse, an `invariant` or `decreases` directive that is not at the start of a loop body, a clause that calls a function that writes to a byte array, a `mutate(x)` effect where `x` is not a `Uint8Array` parameter, a `decreases` measure that is not a `number` (a boolean, an element read), or a second measure on one loop or function. An unknown directive is a warning |

## `.zn` frontend (`ZN`)

| Code | Meaning |
| --- | --- |
| ZN0001 | Syntax error |
| ZN0101 | Unknown name, type or function |
| ZN0102 | Type mismatch (no implicit conversions; the help suggests `as T`) |
| ZN0103 | An integer literal that does not fit its type |
| ZN0104 | A construct `.zn` v0 does not support |
| ZN0105 | Wrong number of arguments |
| ZN0106 | Unknown field, variant, constant or method, or missing struct fields |
| ZN0107 | Something defined or given twice |
| ZN0201 | Assignment to something immutable: a `let` without `mut`, a value parameter, a shared borrow or a loop counter |
| ZN0202 | Use of a value after it was moved |
| ZN0203 | A value declared outside a loop is moved inside it |
| ZN0204 | A move out of a field or out of a borrow |
| ZN0205 | A borrow problem at a call: a missing `&mut`, the same place borrowed mutably twice, or a place read while it is mutably borrowed |
| ZN0206 | A borrow of the wrong kind, or assignment into a slice |
| ZN0301 | A contract-only form (`old`, `result`, `success`, `implies`, ...) outside its clause |
| ZN0302 | A `&mut` parameter written without `mutate(..)` in a declared effect list, or an unknown effect |
| ZN0303 | Warning: a `Result` is ignored |
| ZN0304 | A function that can reach the end of its body without returning a value |

## Core (`ZC`)

| Code | Meaning |
| --- | --- |
| ZC0001 | Ill-formed Core: a frontend or optimization bug. Please report it |
| ZC0002 | A function may finish without returning a value |

## Verification (`ZV`)

| Code | Meaning |
| --- | --- |
| ZV0101 | An effect outside the declared effect set |
| ZV0102 | An allocation on a path declared `allocations 0` |
| ZV0103 | A reachable trap in a function declared `panics never` |

## Proofs (`ZP`)

Emitted by `zoni verify` when Z3 is available (`$ZONI_Z3`, or `z3` on `PATH`). `zoni prove` prints every obligation.

| Code | Meaning |
| --- | --- |
| ZP0001 | An obligation is refuted. Z3 found inputs that satisfy `requires`, and the reference interpreter reproduced the failure on them. The diagnostic gives the counterexample, the failure, the `return` that ran, the returned value and the final values of `&mut` parameters |
| ZP0002 | Warning: an obligation is unproved. Z3 found a model, but the interpreter does not fail on it. The proof is missing a fact, usually a loop `invariant` |
| ZP0003 | The preconditions are unsatisfiable, so every proof about the function is vacuous |
