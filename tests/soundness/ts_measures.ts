// TypeScript termination measures (journal E32). A `number` measure is
// compared by the value JavaScript computes, so the prover's exact-integer
// reading of it counts only where it is that value.
// expect rounding: not-proved
// expect halfSteps: not-proved
// expect exactSteps: proved

// `data.length + 2^53 - i` decreases as a mathematical integer, but past
// 2^53 the doubles round: with three bytes, `3 + 2^53` is `2^53 + 4`, and
// so is `2^53 + 4 - 1`. `zoni run --contracts` traps there, so the measure
// must not be proved.
export function rounding(data: Uint8Array): number {
  "use native"
  let i = 0
  while (i < data.length) {
    "invariant i >= 0"
    "decreases data.length + 9007199254740992 - i"
    i++
  }
  return i
}

// A fractional step from an exact integer. The proof reads `i` as an
// integer at the loop head only if every back edge brings one: that is an
// obligation, and it fails, so neither the measure nor the function is
// proved.
export function halfSteps(data: Uint8Array): number {
  "use native"
  let i = 0
  while (i < data.length) {
    "invariant i >= 0"
    "decreases data.length - i"
    i += 0.5
  }
  return i
}

// The same shape is proved where every step stays within 2^53. (Core allows
// 2^53 - 1 bytes, so `data.length + 1` alone could round.)
export function exactSteps(data: Uint8Array): number {
  "use native"
  let i = 0
  while (i < data.length) {
    "invariant i >= 0 && i <= data.length"
    "decreases data.length - i + 1"
    i++
  }
  return i
}
