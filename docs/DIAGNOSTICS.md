# Diagnostic codes

Every diagnostic has a stable code, a primary location, and optional notes, help and a call path. `zoni check --json` emits one JSON object per line with the fields `severity`, `code`, `message`, `file`, `line`, `column`, `endLine`, `endColumn`, `snippet`, `labels`, `path`, `notes` and `help`.

## TypeScript frontend (`ZT`)

| Code | Meaning |
| --- | --- |
| ZT0001 | TypeScript syntax error |
| ZT0101 | A construct outside the native subset |
| ZT0102 | Missing type annotation on a parameter or return type |
| ZT0103 | `let`/`const` without an initializer |
| ZT0104 | A native function is declared twice |
| ZT0105 | Loose equality (`==`, `!=`) |
| ZT0201 | Unknown name |
| ZT0202 | Call to a function without `"use native"` |
| ZT0203 | Use before declaration (temporal dead zone) |
| ZT0204 | Assignment to a `const` |
| ZT0205 | Wrong number of arguments |
| ZT0301 | Type mismatch in the run-time type model |
| ZT0302 | A value that may be `undefined` where a `number` is required |
| ZT0303 | A function that can fall off its end without returning its declared type |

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
| ZV0201 | A postcondition that may not hold (with a counterexample when one is found) |
| ZV0202 | A precondition of a callee that may not hold at a call site |
