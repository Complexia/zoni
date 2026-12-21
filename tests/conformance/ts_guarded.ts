// Guarded entries (journal E26): an exported function with `number`
// parameters first tests whether each argument is an integer within
// ±(2^47 - 1) and not -0, and if so runs an integer-specialized copy.
// Every other argument must take the original double path, so each
// function here is checked on both sides of the guard.

// -0 must not reach the integer copy: 1 / -0 is -Infinity.
export function reciprocalSign(x: number): number {
  "use native"
  let s = 0
  for (let i = 0; i < 3; i++) s += i
  return 1 / x + s
}

// A counter bounded by the argument: integer when the guard holds.
export function sumBelow(n: number): number {
  "use native"
  let s = 0
  for (let i = 0; i < n; i++) {
    if (i > 100000) break
    s += i
  }
  return s
}

// The parameter is reassigned with a fraction: it cannot be an integer in
// the copy, but the copy must still agree.
export function halveSteps(x: number): number {
  "use native"
  let k = 0
  while (x > 1 && k < 60) {
    x = x / 2
    k++
  }
  return k * 1000 + x
}

// Two parameters: both must pass the guard.
export function window(data: Uint8Array, from: number, to: number): number {
  "use native"
  let s = 0
  let steps = 0
  for (let i = from; i < to; i++) {
    steps++
    if (steps > 1000) break
    s += data[i] ?? 1
  }
  return s
}

// Arithmetic that overflows 2^53 for large guarded inputs must stay exact
// double arithmetic.
export function square(x: number): number {
  "use native"
  return x * x + 1
}

// @numbers reciprocalSign 0 -0 1 -1 0.5 NaN Infinity -Infinity 140737488355327 140737488355328 -140737488355327 -140737488355328
// @numbers sumBelow 0 -0 1 5 10.5 NaN Infinity -1 200000 140737488355327
// @numbers halveSteps 0 -0 1 2 3 7.5 1024 1e300 NaN Infinity -5
// @numbers square 0 -0 3 -3 94906265 94906266 140737488355327 140737488355328 0.5 NaN
// @case window hex:0102030405 0 5
// @case window hex:0102030405 -0 3
// @case window hex:0102030405 1.5 4
// @case window hex:0102030405 -2 2
// @case window hex:0102030405 3 10
// @case window hex:0102030405 NaN 3
// @case window hex:0102030405 0 Infinity
