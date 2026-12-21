// Parameter facts of specialized functions (journal E31).
//
// Number lowering specializes an internal function's `number` parameter to
// an integer when every call in the module passes one. The ranges come from
// an iteration that must reach a post-fixpoint: every call passes what was
// assumed. Each specialized parameter's range then becomes a `requires` of
// the lowered function, and a source `requires` over it is restated rather
// than dropped. Every function here must agree with the double code.

// A result that feeds its own argument: `skip` returns a position at or
// after `start`, and `words` passes it back plus one. Requiring equality of
// assumed and observed ranges never converged (the lower bound rose by one
// per round), so nothing in the module was specialized.
function skip(data: Uint8Array, start: number): number {
  "use native"
  let i = start
  while (i < data.length && data[i]! === 32) i++
  return i
}

export function words(data: Uint8Array): number {
  "use native"
  let i = skip(data, 0)
  let n = 0
  while (i < data.length) {
    n++
    i = skip(data, i + 1)
  }
  return n
}

// The same, moving down: `back` returns a position at or before `end`.
function back(data: Uint8Array, end: number): number {
  "use native"
  let j = end
  while (j > 0 && data[j - 1]! === 32) j--
  return j
}

export function wordsBack(data: Uint8Array): number {
  "use native"
  let i = back(data, data.length)
  let n = 0
  while (i > 0) {
    n++
    i = back(data, i - 1)
  }
  return n
}

// A bound that keeps loosening: `dec`'s argument falls by one per round
// with no limit, so `dec` must stay a double function. `pick` must still be
// specialized: one parameter that never settles no longer costs the module
// every specialization.
function dec(x: number): number {
  "use native"
  return x - 1
}

function pick(data: Uint8Array, what: number): number {
  "use native"
  let n = 0
  for (let i = 0; i < data.length; i++) {
    if (data[i]! === 32) n++
  }
  return what === 1 ? n : -n
}

export function drift(data: Uint8Array): number {
  "use native"
  let i = 0
  for (let k = 0; k < data.length; k++) i = dec(i)
  return i + pick(data, 1) + pick(data, 0)
}

// A `requires` over a specialized parameter is restated, not dropped. Before,
// `zoni prove --lowered` refuted the conversion with `i = -1`, an input the
// `requires` excludes.
function at(data: Uint8Array, i: number): number {
  "use native"
  "requires i >= 0 && i < data.length"
  const c = data[i]!
  return c < 128 ? 1 : 2
}

export function total(data: Uint8Array): number {
  "use native"
  let s = 0
  for (let i = 0; i < data.length; i++) s += at(data, i)
  return s
}

// A specialized parameter's range is a `requires`: callers pass only 0 and
// 1, so `count` requires `0 <= what <= 1`. Before, it was only a loop
// invariant, refuted on entry with `what = 2`.
function count(data: Uint8Array, what: number): number {
  "use native"
  let n = 0
  for (let i = 0; i < data.length; i++) {
    if (data[i]! === 32) n++
  }
  return what === 1 ? n : -n
}

export function spaces(data: Uint8Array): number {
  "use native"
  return count(data, 1) + count(data, 0)
}

// A callee with a `requires` and no `ensures` is inlined, with its
// `requires` checked at the call (review 14). Once its `requires` was
// restated, a modular call lost what the caller needs about the result, and
// `readTwo` was no longer proved trap-free.
function firstOr(data: Uint8Array, i: number): number {
  "use native"
  "requires i >= 0"
  if (i >= data.length) return 0
  return i
}

export function readTwo(data: Uint8Array): number {
  "use native"
  if (data.length === 0) return 0
  const j = firstOr(data, 1)
  return data[j] ?? 7
}

// A call in a branch the analysis finds unreachable records no observation
// (review 14): `mid` is only called with `m = 1`, so `h(k + 2)` never runs
// and must not cost `h` its specialization.
function h(x: number): number {
  "use native"
  return x + 1
}

function mid(data: Uint8Array, m: number): number {
  "use native"
  const k = data.length
  return m === 1 ? h(k) : h(k + 2)
}

export function viaLiveBranch(data: Uint8Array): number {
  "use native"
  return mid(data, 1)
}

// @case words hex:
// @case words hex:20
// @case words hex:2020
// @case words hex:61
// @case words hex:206120
// @case words hex:6120616220
// @case words hex:20206162636420206566
// @case wordsBack hex:
// @case wordsBack hex:20
// @case wordsBack hex:61
// @case wordsBack hex:206120
// @case wordsBack hex:6120616220
// @case wordsBack hex:20206162636420206566
// @case drift hex:
// @case drift hex:2061
// @case drift hex:202020
// @case total hex:
// @case total hex:7f80
// @case total hex:00ff2041
// @case spaces hex:
// @case spaces hex:2020
// @case spaces hex:612062
// @case readTwo hex:
// @case readTwo hex:05
// @case readTwo hex:0509
// @case viaLiveBranch hex:
// @case viaLiveBranch hex:0102
