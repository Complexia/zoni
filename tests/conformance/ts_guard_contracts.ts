// Guarded clones carry the range their guard establishes as a `requires`,
// so the clone is proved for exactly the calls the guard lets through, and
// Z3 checks that `requires` at the call in the entry (journal E26).

// Proved: the clone's `x + 1` cannot overflow within ±(2^47 - 1).
export function okInt(x: number): number {
  "use native"
  "requires x >= 0 && x <= 1000"
  "ensures result >= 1"
  return x + 1
}

// The contract is wrong (x = 6 returns 7): refuted on the clone too.
export function wrongInt(x: number): number {
  "use native"
  "ensures result !== 7"
  return x + 1
}

// @numbers okInt 0 1 999 1000
// @numbers wrongInt 0 1 5 7 -0 0.5 NaN
