// Loop invariants in TypeScript ("invariant .." directives). Loop-carried
// numbers stay exact integers only where that is proved.
// expect sumTo: proved
// expect sumToUnbounded: not-proved
// expect indexOf: proved
// expect lossyHash: not-proved

export function sumTo(bytes: Uint8Array): number {
  "use native"
  "requires bytes.length <= 1000000"
  "ensures result >= 0 && result <= 255 * bytes.length"
  let s = 0
  for (let i = 0; i < bytes.length; i++) {
    "invariant i >= 0 && i <= bytes.length"
    "invariant s >= 0 && s <= 255 * i"
    s = s + bytes[i]
  }
  return s
}

// Without a bound on the length, 255 * i may exceed 2^53 and round.
export function sumToUnbounded(bytes: Uint8Array): number {
  "use native"
  "ensures result >= 0 && result <= 255 * bytes.length"
  let s = 0
  for (let i = 0; i < bytes.length; i++) {
    "invariant i >= 0 && i <= bytes.length"
    "invariant s >= 0 && s <= 255 * i"
    s = s + bytes[i]
  }
  return s
}

export function indexOf(bytes: Uint8Array, b: number): number {
  "use native"
  "ensures result === -1 || (result >= 0 && result < bytes.length && bytes[result] === b)"
  for (let i = 0; i < bytes.length; i++) {
    "invariant i >= 0"
    if (bytes[i] === b) return i
  }
  return -1
}

// FNV-1a written with `*` instead of Math.imul: the product reaches 2^56,
// so JavaScript rounds it and the hash is not FNV-1a.
export function lossyHash(bytes: Uint8Array): number {
  "use native"
  "ensures result >= 0 && result <= 4294967295"
  let h = 2166136261
  for (let i = 0; i < bytes.length; i++) {
    "invariant i >= 0 && h >= 0 && h <= 4294967295"
    h = ((h ^ bytes[i]) * 16777619) % 4294967296
    if (h < 0) h = h + 4294967296
  }
  return h
}

// An invariant is assumed at the loop head as it was proved. `n` is read as
// an integer there, of which the clause says `n === 0`; at the back edge it
// is a double, and `1 + 2^53` rounds to `2^53`. Assumed without the
// condition that the sum is exact, it proved a contract that is false.
// expect rounded: unproved
export function rounded(data: Uint8Array, half: boolean): number {
  "use native"
  "ensures result === 0"
  let n = 0
  for (let i = 0; i < data.length; i++) {
    "invariant n + 9007199254740992 === 9007199254740992"
    if (n === 1) return 7
    const y = half ? 0.5 : 1
    if (y === 1) n = y
  }
  return 0
}
// Where the clause's own sums are exact, it is assumed in full.
// expect exactSum: proved
export function exactSum(data: Uint8Array): number {
  "use native"
  "ensures result === 6"
  let n = 0
  for (let i = 0; i < 3; i++) {
    "invariant i >= 0 && i <= 3 && n >= 0 && n <= 6 && n + n === 4 * i"
    n = n + 2
  }
  return n
}
