// Calls inside termination measures and contract clauses (journal E32
// review). A clause is not part of the program: JavaScript never evaluates
// it, and the compiled code drops it. The reference interpreter evaluates
// measures only under `--contracts`, and a call made while it evaluates a
// clause or a measure checks no measure itself; otherwise a measure that
// calls a function of its own cycle evaluates measures inside measures
// without end. `cli/tests/conformance.rs` (`measure_calls`) runs these.
// expect h: proved
// expect cycleMeasure: refuted
// expect isEven: proved
// expect isOdd: proved
// expect evenEnsures: not-proved
// expect oddEnsures: proved
// expect loopCallsSelf: proved
// expect selfEnsures: not-proved
// expect deepMeasure: proved

// Never returns: only a measure calls it.
function spin(n: number): number {
  "use native"
  while (n === n) { n = n + 0 }
  return n
}

// `zoni run` without `--contracts` must not evaluate the measure, so it
// returns 0 at once, as Node does.
export function h(n: number): number {
  "use native"
  let i = 3
  while (i > 0) {
    "decreases i + (spin(n) > 0 ? 0 : 0)"
    i--
  }
  return i
}

// The measure is the function itself: `cycleMeasure(n)` is 0 for every
// `n`, so it does not decrease. `zoni run --contracts` traps that, and
// neither it nor `zoni prove` recurses without end.
export function cycleMeasure(n: number): number {
  "use native"
  "requires n >= 0 && n <= 100 && Math.floor(n) === n"
  "decreases cycleMeasure(n)"
  if (n > 0) return cycleMeasure(n - 1)
  return 0
}

// A measure that calls a function of its own cycle; the call's value is
// ignored, so the measure is `n`. The trivial `ensures` keeps the calls
// between the two modular (a callee without one is inlined), which halves
// the obligations.
export function isEven(n: number): boolean {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  "ensures result || !result"
  "decreases n + (isOdd(n) ? 0 : 0)"
  if (n === 0) return true
  return isOdd(n - 1)
}

export function isOdd(n: number): boolean {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  "ensures result || !result"
  "decreases n"
  if (n === 0) return false
  return isEven(n - 1)
}

// An `ensures` that calls the other function of the cycle with the same
// argument: not a recursive call of the program, so its measure is not
// checked (it would not decrease). The clause doubles the work per level,
// so the bound is small.
export function evenEnsures(n: number): boolean {
  "use native"
  "requires n >= 0 && n <= 12 && Math.floor(n) === n"
  "ensures result !== oddEnsures(n)"
  "decreases n"
  if (n === 0) return true
  return oddEnsures(n - 1)
}

export function oddEnsures(n: number): boolean {
  "use native"
  "requires n >= 0 && n <= 12 && Math.floor(n) === n"
  "decreases n"
  if (n === 0) return false
  return evenEnsures(n - 1)
}

// A loop measure that calls the enclosing recursive function.
export function loopCallsSelf(n: number): number {
  "use native"
  "requires n >= 0 && n <= 100 && Math.floor(n) === n"
  "decreases n"
  let i = 3
  while (i > 0) {
    "invariant i >= 0 && i <= 3"
    "decreases i + (loopCallsSelf(n) > 0 ? 0 : 0)"
    i--
  }
  if (n === 0) return 0
  return loopCallsSelf(n - 1)
}

// An `ensures` that calls its own function on the same argument never
// finishes evaluating: `zoni run --contracts` reports the call-depth limit
// rather than overflowing the native stack.
export function selfEnsures(n: number): number {
  "use native"
  "requires n >= 0 && n <= 100 && Math.floor(n) === n"
  "ensures result === selfEnsures(n)"
  "decreases n"
  if (n > 0) return selfEnsures(n - 1)
  return 0
}

function deep(n: number): number {
  "use native"
  "requires n >= 0 && n <= 10000 && Math.floor(n) === n"
  if (n === 0) return 0
  return deep(n - 1)
}

// A measure that runs out of call depth is not a measure that failed to
// decrease, nor one that is skipped: `zoni run --contracts` reports the
// call-depth limit.
export function deepMeasure(n: number): number {
  "use native"
  let i = 3
  while (i > 0) {
    "decreases i + (deep(5000) > 0 ? 0 : 0)"
    i--
  }
  return i
}
