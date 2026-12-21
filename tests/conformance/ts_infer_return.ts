// Functions without a return type annotation. The return type is inferred
// from the values the body returns and whether it can reach its end, and
// the function is then translated as if it had been annotated with it.

// `number`: bit operations as in uuid's md5 helpers, called before they
// are declared.
export function md5Step(a: number, b: number, x: number, s: number) {
  "use native"
  return safeAdd(rotl(safeAdd(a, x), s), b)
}

function safeAdd(x: number, y: number) {
  "use native"
  const lsw = (x & 0xffff) + (y & 0xffff)
  const msw = (x >> 16) + (y >> 16) + (lsw >> 16)
  return (msw << 16) | (lsw & 0xffff)
}

function rotl(num: number, cnt: number) {
  "use native"
  return (num << cnt) | (num >>> (32 - cnt))
}

export function rotlOf(num: number, cnt: number) {
  "use native"
  return rotl(num, cnt)
}

// `number`, with ordinary double arithmetic (no integer is assumed).
export function padLen(len: number, block: number) {
  "use native"
  return (block - (len % block)) % block
}

// `boolean`.
export function inRange(x: number, lo: number, hi: number) {
  "use native"
  if (x !== x) return false
  return lo <= x && x <= hi
}

// `number | undefined`: it can reach its end.
export function positive(x: number) {
  "use native"
  if (x > 0) return x
}

// `number | undefined`: `return;` returns `undefined`.
export function bareReturn(x: number) {
  "use native"
  if (x < 0) return
  return x * 2
}

// `number | undefined`: an element read can be `undefined`.
export function readAt(bytes: Uint8Array, i: number) {
  "use native"
  return bytes[i]
}

// fflate's 2-byte reader: `undefined` bytes become 0 through `|`.
export function b2(d: Uint8Array, b: number) {
  "use native"
  return d[b] | (d[b + 1] << 8)
}

// The inferred type is used by its callers: `number | undefined` here.
export function readOr(bytes: Uint8Array, i: number, d: number): number {
  "use native"
  return readAt(bytes, i) ?? d
}

// Mixed `number`, `number | undefined` and `undefined` returns.
export function mixed(bytes: Uint8Array, i: number) {
  "use native"
  if (i < 0) return undefined
  if (i === 0) return 1
  return bytes[i - 1]
}

// Finite inputs only: from -Infinity, `x + 1` never reaches 3.
// @numbers loopExit 0 -0 1 2.5 2.9999999999999996 3 5 5.5 6 1e300 -7 -0.5 NaN Infinity
// @numbers loopExitTyped 0 -0 1 2.5 2.9999999999999996 3 5 5.5 6 1e300 -7 -0.5 NaN Infinity
// A `do … while` the function can leave: the inferred type must include
// `undefined` (the loop's exit is in its step).
export function loopExit(x: number) {
  "use native"
  do {
    if (x > 5) return x
    x = x + 1
  } while (x < 3)
}

// The same, annotated. This used to be compiled without the final
// `return undefined`, so the native builds returned garbage.
export function loopExitTyped(x: number): number | undefined {
  "use native"
  do {
    if (x > 5) return x
    x = x + 1
  } while (x < 3)
}

// `void`: no value is returned. Its caller sees `undefined`.
function noValue(x: number) {
  "use native"
  if (x > 0) return
  const y = x + 1
}

export function callsNoValue(x: number): number {
  "use native"
  noValue(x)
  return x
}
