# Demonstration: a zero-allocation header parser and a hidden allocation

`headers.ts` scans HTTP/1.1 request heads in place. Every native function declares `"allocations 0"` and `"effects {}"`. `zoni verify headers.ts` proves both from the call graph.

**The task.** Make header-name matching case-insensitive without allocating or copying the input.

**The plausible first attempt** (`tasks/case-insensitive-attempt.ts`) copies the field out with `buf.slice(...)` and compares the copy. The helper carries no budget of its own, so the mistake sits one call below the function that made the promise. Every functional test still passes:

```text
$ zoni diff tasks/case-insensitive-attempt.ts --native
272 cases, 0 mismatches across node, core, lowered, native
```

The compiler still rejects it, and names the exact call:

```text
$ zoni verify tasks/case-insensitive-attempt.ts
error[ZV0102]: `valueStart` requires zero heap allocations, but this operation allocates
  --> tasks/case-insensitive-attempt.ts:30:17
   |
30 |   const field = buf.slice(at, at + name.length)
   |                 ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = path:
      valueStart at tasks/case-insensitive-attempt.ts:46:9: calls `fieldMatches`
      -> fieldMatches at tasks/case-insensitive-attempt.ts:30:17: `slice` copies the bytes into a new heap buffer
  = note: the copy's size depends on the input
  = help: alternative available: `subarray(begin, end)` returns a view of the same bytes without copying
```

**The repair** (`tasks/case-insensitive.ts`) compares in place, so `zoni verify` passes and the differential tests still agree. The native builds confirm it dynamically:

```text
$ ZONI_STATS=1 ./case-insensitive-attempt contentLengthOf <request> <name>   # allocations: 1
$ ZONI_STATS=1 ./case-insensitive contentLengthOf <request> <name>           # allocations: 0
```

What the reviewer sees: the behavior that changed (names now match case-insensitively), the guarantees that did not (`allocations 0`, `effects {}`, no reachable traps), and the evidence for each (`zoni verify --json`).

**Friction, recorded honestly.** In the repaired version, `lower(buf[at + k])` is rejected (`ZT0302`): TypeScript types the element read as `number`, but it can be `undefined`. The fix is `lower(buf[at + k] ?? 0)`, which makes the out-of-range case explicit. The bounds check in `fieldMatches` already guarantees the read is in range. The interval analysis cannot yet see that, because `at` is a parameter, so the read keeps its run-time check.
