// Interprocedural specialization: internal functions whose number
// parameters only ever receive exact integers become integer code. These
// cases make sure the edges keep JavaScript semantics.

function ident(x: number): number {
  "use native"
  return x
}

/** -0 is not an integer form: 1 / -0 must stay -Infinity. */
export function viaNegZero(a: number): number {
  "use native"
  return 1 / ident(-0) + ident(a) * 0
}

function half(x: number): number {
  "use native"
  return x / 2
}

/** The parameter is an integer, but the result is not. */
export function halves(a: number): number {
  "use native"
  return half(3) + half(a)
}

function at(buf: Uint8Array, i: number): number {
  "use native"
  return buf[i] ?? -1
}

/** Only integer indices reach `at`, so it becomes an integer read. */
export function firstOdd(buf: Uint8Array): number {
  "use native"
  for (let i = 0; i < buf.length; i++) {
    if (at(buf, i) % 2 === 1) return i
  }
  return -1
}

/** Called with arbitrary numbers from outside, and with integers inside:
 *  the exported entry keeps full number semantics. */
export function clampIndex(x: number, n: number): number {
  "use native"
  if (x < 0) return 0
  if (x >= n) return n - 1
  return x
}

export function lastByte(buf: Uint8Array): number {
  "use native"
  return at(buf, clampIndex(buf.length - 1, buf.length))
}

function scale(x: number, k: number): number {
  "use native"
  return x * k
}

/** `scale`'s first argument is arbitrary at one call site. */
export function mixed(a: number): number {
  "use native"
  return scale(3, 4) + scale(a, 2)
}
