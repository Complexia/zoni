// Guarded clones carry the range their guard establishes as a `requires`,
// so the clone is proved for exactly the calls the guard lets through, and
// Z3 checks that `requires` at the call in the entry (journal E26).

// Trap-free: the clone's `x + 1` cannot overflow within ±(2^47 - 1).
export function inc(x: number): number {
  "use native"
  return x + 1
}

// A function with a contract gets no guarded entry, so its contract is
// proved about the entry itself.
export function okInt(x: number): number {
  "use native"
  "requires x >= 0 && x <= 1000"
  "ensures result >= 1"
  return x + 1
}

// @numbers inc 0 1 -1 -0 0.5 NaN 140737488355327 140737488355328 9007199254740991 -9007199254740993
// @numbers okInt 0 1 999 1000
