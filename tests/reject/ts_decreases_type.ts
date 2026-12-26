// expect: ZT0401
// message: a `decreases` measure must be a `number`, not `boolean`
// message: a `decreases` measure must be a `number`, not `number | undefined (an element read)`
// A termination measure is a list of numbers: not a boolean, and not an
// element read, which is `undefined` out of range.
export function countdown(n: number): number {
  "use native"
  let i = n
  while (i > 0) {
    "decreases i > 0"
    i--
  }
  return i
}

export function bytes(data: Uint8Array): number {
  "use native"
  let i = 0
  while (i < data.length) {
    "decreases data[i]"
    i++
  }
  return i
}
