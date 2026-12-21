# Strict JSON validator

`json.ts` is a strict [RFC 8259](https://www.rfc-editor.org/rfc/rfc8259) JSON validator over bytes, written in the native TypeScript subset and independently of other projects:

```typescript
export function validateJson(data: Uint8Array): boolean  // exactly one JSON text, in well-formed UTF-8
export function jsonDepth(data: Uint8Array): number      // deepest nesting (0 for a scalar), or -1 if invalid
```

It is plain TypeScript: Node and Bun run it unchanged, and Zoni compiles it to native code that runs at the speed of a hand-written Rust validator (see [bench/json](../../bench/json/README.md)).

```sh
zoni run   examples/json/json.ts validateJson hex:7b2261223a5b315d7d   # {"a":[1]}: true
zoni prove examples/json/json.ts               # every obligation proved, on Core
zoni prove --lowered examples/json/json.ts     # and on the code number lowering produces
zoni build --strict --evidence ev.json examples/json/json.ts -o json
python3 examples/json/difftest.py fixed        # the corpus against JSON.parse, every engine (full: 368,260 cases)
```

## What it accepts

Exactly what `JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes))` accepts, up to a nesting depth of 256:

- one value, with optional whitespace (space, tab, line feed, carriage return) around and between tokens, and nothing else;
- `true`, `false`, `null`; numbers `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`, of any length or magnitude;
- strings without raw bytes below 0x20, with the escapes `\" \\ \/ \b \f \n \r \t` and `\u` plus four hex digits. A `\u` escape may name a lone surrogate (`"\ud800"`): RFC 8259's grammar allows it (section 8.2 only warns about it), and so does `JSON.parse`;
- well-formed UTF-8 (RFC 3629, section 4), checked byte by byte: no overlong forms (`C0 80`, `E0 80 80`, `F0 80 80 80`), no encoded surrogates (`ED A0 80`), nothing above U+10FFFF (`F4 90 80 80`), no stray continuation bytes, no truncated sequences, no `F5`–`FF`. Non-ASCII bytes outside strings are never valid JSON anyway.

Two choices that RFC 8259 leaves open:

- **A byte order mark is rejected.** Section 8.1 says parsers MAY ignore one. `ignoreBOM: true` in the oracle keeps it, and `JSON.parse` then rejects U+FEFF as a token.
- **At most 256 levels of nesting.** Section 9 lets an implementation limit the depth. The native subset has no arrays, so the container stack is eight 32-bit words held in locals (`top`, `s1` … `s7`), one bit per level. 256 is twice serde_json's default limit (128). Node's `JSON.parse` has no fixed limit, so the oracle rejects deeper texts itself, with a depth it counts independently.

Duplicate keys are allowed, as the RFC allows (it says only that names SHOULD be unique). The validator never recurses, so its call depth is constant.

## Correctness evidence

**Differential testing.** `corpus.mjs` generates a deterministic corpus, and the oracle (Node 26's `TextDecoder` and `JSON.parse`) gives each case its expected answer. It includes:

- every input of one byte, and in the full corpus of two bytes;
- hand-written cases for each part of the grammar, valid and invalid, and every byte after a backslash or in each position of a `\u` escape;
- every byte alone in a string and after a valid character, and UTF-8 sequences at every boundary of RFC 3629's table (in the full corpus every `lead, second` pair with valid later bytes);
- 1,386 combinations of sign, integer, fraction and exponent parts;
- nesting at depths around each 32-level word and around the limit (31–33, 63–65, 255–257, up to 100,000 in the full corpus), with every mix of arrays and objects and a wrong closer at chosen levels;
- generated documents (escapes, multi-byte characters, all whitespace, numbers of every form), every prefix of some of them, and byte mutations (replacement, insertion, deletion, duplication).

| Corpus | Cases | Valid | Engines that agree on every case | Match the oracle |
| --- | ---: | ---: | --- | --- |
| fixed (`corpus.tsv`, used by `cargo test`) | 9,562 | 883 | Node (the TypeScript), Core, lowered Core, C, Rattle dialect via `rustc`, Rattle, proved Rattle | C, Bun, Core, lowered Core, Node, `bench/json/reference.rs` |
| full (`difftest.py full`) | 368,260 | 40,981 | Node, Core, lowered Core, C, `rustc` | C, Bun, `bench/json/reference.rs` |

`json_validator_corpus` in `cli/tests/conformance.rs` runs the fixed corpus in the interpreter on Core and lowered Core (no tools needed), and through the C build and Node when they are installed. `difftest.py fixed` also checks that `corpus.tsv` is still what the generator and the oracle produce.

**Proofs.** With Z3 5.5.0, `zoni prove` proves every obligation, on Core (`scan`: 104 of 104) and after number lowering (`scan`: see the journal, E30). What that establishes:

- **No traps** in any function, for every input: no out-of-bounds read, no overflow, no failed conversion. After lowering, all 35 byte reads are plain indexing that lowering showed in bounds, and Z3 proves each one, so the C build omits every bounds and overflow check (`--no-trap-proofs` keeps them).
- **`jsonDepth`'s contract:** the result is an integer in `[-1, 256]`. That is all the contract says. It does not say the validator is correct: that rests on the differential tests above.
- **Loop invariants** (`i` stays within `[0, data.length]`, `depth <= deepest <= 256`), which the proofs need.
- `panics never`, `allocations 0` and `effects {}` for both exported functions.

`zoni build --strict --evidence` passes with the C backend. The evidence says what each of those rests on: Z3 and Zoni's SMT encoding, the TypeScript → Core translation (tested, not proved), and the C backend and Clang, which are trusted (docs/TRUST.md). **Termination is not established**: the functions have loops, and Zoni proves termination only for loop-free code, so only partial correctness is claimed.

With `--backend rattle --proved`, Rattle proves the executable free of undefined behavior and every function free of panics. It could not prove `jsonDepth`'s `ensures` about the compiled code, so `--strict` fails on that backend (the contract is still proved on Core), and a non-strict build leaves the clause out and says so.

## How it is written, and why

One function, `scan`, reads the text token by token. A `state` says which tokens may come next (a value; a value or `]`; a key or `}`; a key; `:`; `,` or a closer), and the bit stack says which container is open. Strings, numbers and literals are scanned inline. Only byte classes (`isHex`, `isDigit`, `isCont`) are separate functions.

That shape is partly forced by the current subset and its analyses. A more modular version, with `skipWs`, `scanString` and `scanNumber` helpers that return the next position, translates, but compiles to code that is 4–9× slower and cannot be proved trap-free. The reasons, each recorded in [docs/COMPATIBILITY.md](../../docs/COMPATIBILITY.md#gaps-found-by-workloads) and in the journal (E30):

1. A helper whose result feeds its own argument (`i = skipWs(data, i + 1)`) keeps every position a double: the interprocedural fixpoint never settles, so nothing in the module is specialized.
2. A `requires` on a helper whose parameters lowering specializes is dropped from the lowered code, so its trap proof fails on inputs the `requires` excludes.
3. A mode parameter (`scan(data, what)` called with 0 and 1) becomes a loop invariant `0 <= what <= 1` that the lowered proof cannot establish, since nothing states it as a `requires`.
4. An element read cannot be passed to a `number` parameter even behind an `i < n` check (ZT0302), and a `number | undefined` parameter is not narrowed by `c !== undefined` (ZT0301), only a `const` copy is. Hence `isDigit(c: number | undefined)` with `const v = c`.
5. Guards are written `i >= n - 5`, not `i + 5 >= n`: on Core a slice can hold up to 2^53 − 1 bytes, where `i + 5` is not exact, and the source-level proof needs it to be.
