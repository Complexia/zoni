// Termination of TypeScript loops and recursion through `decreases`
// measures (journal E32). A strict build passes, and the evidence says
// "proved" for every function.
//
// A measure is a list of `number` expressions, read as JavaScript reads
// them (IEEE doubles). Where it must decrease, each clause must be a
// natural number: Z3 proves it finite, integral and non-negative, and that
// every exact-integer step in it stays within 2^53, so the value it reasons
// about is the value JavaScript computes. None of that is assumed.
//
// `countdownFloor` runs forever on `Infinity` or on a number past 2^53
// (its `requires` rules them out), so `zoni diff` gives it other inputs:
// @numbers countdownFloor 0 -0 1 2 7 0.5 2.5 255 1000000 -1 NaN -Infinity 1e-300
// The recursive ones leave out depths between Zoni's call-depth limit and
// Node's stack size, where only Node completes (docs/TYPESCRIPT_SUBSET.md,
// "Boundary"); far past both, each runs out:
// @numbers sumTo 0 -0 1 2 7 255 1000 0.5 -1 NaN Infinity 1e21
// @numbers isEven 0 -0 1 2 7 255 1000 0.5 -1 NaN Infinity 1e21
// @numbers isOdd 0 -0 1 2 7 255 1000 0.5 -1 NaN Infinity 1e21

// A countdown. `i` starts as an exact integer (a length) and the proof
// keeps it one, so the measure needs no invariant.
export function countdown(data: Uint8Array): number {
  "use native"
  let i = data.length
  while (i > 0) {
    "decreases i"
    i--
  }
  return i
}

// A loop over `data.length`. The invariant gives `i` a lower bound at the
// loop head: without one, `i` could be any integer down to -2^53 there, and
// `data.length - i` would round instead of decreasing.
export function indexOf(data: Uint8Array, b: number): number {
  "use native"
  for (let i = 0; i < data.length; i++) {
    "invariant i >= 0"
    "decreases data.length - i"
    if (data[i] === b) return i
  }
  return -1
}

// A countdown over a `number` that need not be an integer: the measure
// `Math.floor(n)` is one, and the invariant keeps it finite (with
// `n = Infinity`, `n - 1` is `Infinity` and the loop never ends).
export function countdownFloor(n: number): number {
  "use native"
  "requires n <= 1000000"
  while (n > 0) {
    "invariant n <= 1000000"
    "decreases Math.floor(n)"
    n = n - 1
  }
  return n
}

// The measure decreases only because of the invariant: without it, `j - i`
// could be negative at the head, since the condition is `i !== j`.
export function meet(data: Uint8Array): number {
  "use native"
  let i = 0
  let j = data.length
  while (i !== j) {
    "invariant 0 <= i && i <= j && j <= data.length"
    "decreases j - i"
    if (data[i] === 0) {
      i++
    } else {
      j--
    }
  }
  return i
}

// Lexicographic: `x` decreases, or `x` stays and `y` decreases.
export function lex(data: Uint8Array): number {
  "use native"
  let x = data.length
  let y = 0
  while (x > 0 || y > 0) {
    "invariant x >= 0 && y >= 0 && y <= 10"
    "decreases x, y"
    if (y > 0) {
      y--
    } else {
      x--
      y = 10
    }
  }
  return x + y
}

// `do … while`: the measure is taken at the start of each iteration.
export function skipZeros(data: Uint8Array): number {
  "use native"
  let i = 0
  do {
    "invariant i >= 0 && i <= data.length"
    "decreases data.length - i"
    i++
  } while (i < data.length && data[i] === 0)
  return i
}

// Recursion: the measure of every recursive call is smaller. The
// `requires` makes `n` a natural number; it is not assumed.
export function sumTo(n: number): number {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  "decreases n"
  if (n === 0) return 0
  return n + sumTo(n - 1)
}

// Mutual recursion: one measure across the cycle.
export function isEven(n: number): boolean {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  "decreases n"
  if (n === 0) return true
  return isOdd(n - 1)
}

export function isOdd(n: number): boolean {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  "decreases n"
  if (n === 0) return false
  return isEven(n - 1)
}
