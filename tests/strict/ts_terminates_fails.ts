// TypeScript measures that do not establish termination (journal E32).
// Each fails a strict build with its reason. Some of these loops really
// never end on some inputs; the others have a measure that is not a natural
// number, which the prover never assumes away. The `@numbers` lines keep
// `zoni diff` to inputs on which they end (JavaScript would run forever on
// the others too).
// @numbers halfSteps 0 -0 1 2 2.5 7 100 0.5 -1 NaN -Infinity
// @numbers infiniteBound 0 -0 1 2 7 255 1000 0.5 -1 NaN -Infinity
// @numbers nanBound 0 -0 1 2 7 255 1000 0.5 -1 -Infinity
// @numbers halved 0 -0 1 2 7 255 1000 0.5 -1 NaN -Infinity

// The measure stops decreasing after 64 bytes, and on a longer input the
// loop never ends. Refuted, and replayed by the interpreter.
export function noProgress(data: Uint8Array): number {
  "use native"
  let i = 0
  while (i < data.length) {
    "invariant i >= 0"
    "decreases data.length - i"
    if (i < 64) i++
  }
  return i
}

// Off by one: the measure is -1 when the last iteration starts. The loop
// ends, but a negative measure proves nothing, and every non-empty input
// shows it.
export function offByOne(data: Uint8Array): number {
  "use native"
  let i = 0
  while (i < data.length) {
    "invariant i >= 0"
    "decreases data.length - i - 2"
    i++
  }
  return i
}

// A fractional step: `i -= 0.5` (counting up with `i += 0.5` is the same).
// The loop ends, but after one step its measure is not an integer, on every
// input the `requires` allows.
export function halfSteps(n: number): number {
  "use native"
  "requires n >= 1 && n <= 100"
  let i = n
  while (i > 0) {
    "decreases i"
    i -= 0.5
  }
  return i
}

// An infinite bound: with `n = Infinity` the loop never ends (`Infinity - 1`
// is `Infinity`), and the measure is `Infinity`, not an integer. Every
// other allowed `n` is a small integer, for which it ends.
export function infiniteBound(n: number): number {
  "use native"
  "requires n === Infinity || (n >= 0 && n <= 1000 && Math.floor(n) === n)"
  let i = n
  while (i > 0) {
    "invariant (i === Infinity && n === Infinity) || (i <= 1000 && Math.floor(i) === i)"
    "decreases i"
    i--
  }
  return i
}

// A NaN bound: `!(NaN <= 0)` is true and `NaN - 1` is NaN, so the loop
// never ends, and the measure is NaN. Every other allowed `n` is a small
// integer, for which it ends.
export function nanBound(n: number): number {
  "use native"
  "requires n !== n || (n >= 0 && n <= 1000 && Math.floor(n) === n)"
  let i = n
  while (!(i <= 0)) {
    "invariant (i !== i && n !== n) || (i <= 1000 && Math.floor(i) === i)"
    "decreases i"
    i--
  }
  return i
}

// A measure over a non-integer: the loop ends, but half of an odd count is
// not a natural number.
export function halved(n: number): number {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  let i = n
  while (i > 0) {
    "invariant i <= 1000 && Math.floor(i) === i"
    "decreases i * 0.5"
    i--
  }
  return i
}

// Recursion with a measure that is not an integer when `n` is not.
export function down(n: number): number {
  "use native"
  "requires n >= 0 && n <= 100"
  "decreases n"
  if (n < 1) return 0
  return down(n - 1)
}
