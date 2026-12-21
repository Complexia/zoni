// Optional parameters (`x?: number`) and defaults (`x = d`). A missing
// argument is `undefined`. A default applies when the argument is
// `undefined`, whether it was left out or passed explicitly, and is
// evaluated left to right with the earlier parameters in scope. The
// entry points below call internal functions every way they can be
// called, since an argument of type `number | undefined` has no
// command-line form.

function scale(x: number, k = 2): number {
  "use native"
  return x * k
}

function offset(x: number, by?: number): number {
  "use native"
  return x + (by ?? 0.5)
}

function isMissing(x?: number): boolean {
  "use native"
  return x === undefined
}

// A default that uses an earlier parameter, and one that is assigned.
function span(from: number, to: number = from + 1, step = (to - from) / 4): number {
  "use native"
  if (step === 0) step = 1
  return (to - from) / step
}

// A default with a call, which runs only when the default is needed.
function twice(x: number): number {
  "use native"
  return x * 2
}

function lazy(x: number, y = twice(x)): number {
  "use native"
  return x + y
}

// A default before a required parameter: callers pass `undefined` for it.
function before(a = 10, b: number): number {
  "use native"
  return a - b
}

// The inferred return type with a default parameter.
function inferred(x: number, k = -0) {
  "use native"
  return x * k
}

export function callScale(x: number, k: number): number {
  "use native"
  return scale(x) + scale(x, k) * 3 + scale(x, undefined) * 5
}

export function callOffset(x: number, by: number): number {
  "use native"
  return offset(x) * 7 + offset(x, by)
}

export function missing(x: number): number {
  "use native"
  let n = 0
  if (isMissing()) n += 1
  if (isMissing(undefined)) n += 2
  if (isMissing(x)) n += 4
  return n
}

export function callSpan(a: number, b: number, c: number): number {
  "use native"
  return span(a) + span(a, b) * 3 + span(a, b, c) * 5 + span(a, undefined, c) * 7
}

export function callLazy(x: number, y: number): number {
  "use native"
  return lazy(x) + lazy(x, y) * 3
}

export function callBefore(a: number, b: number): number {
  "use native"
  return before(undefined, b) + before(a, b) * 3
}

// An element read passes `undefined` when it is out of range.
export function viaRead(bytes: Uint8Array, i: number): number {
  "use native"
  return scale(1, bytes[i]) + offset(2, bytes[i]) * 3
}

export function callInferred(x: number, k: number): number {
  "use native"
  return 1 / inferred(x) + inferred(x, k)
}
