// Element reads that may be out of range, `undefined`, views and copies.

export function at(bytes: Uint8Array, i: number): number | undefined {
  "use native"
  return bytes[i]
}

export function atOr(bytes: Uint8Array, i: number): number {
  "use native"
  return bytes[i] ?? 255
}

export function sameAt(bytes: Uint8Array, i: number, j: number): boolean {
  "use native"
  return bytes[i] === bytes[j]
}

export function isUndefined(bytes: Uint8Array, i: number): boolean {
  "use native"
  return bytes[i] === undefined
}

export function plusOne(bytes: Uint8Array, i: number): number {
  "use native"
  return bytes[i] + 1
}

export function viewSum(bytes: Uint8Array, a: number, b: number): number {
  "use native"
  const view = bytes.subarray(a, b)
  let s = 0
  for (let i = 0; i < view.length; i++) s += view[i]
  return s
}

export function copyLength(bytes: Uint8Array, a: number): number {
  "use native"
  const copy = bytes.slice(a)
  return copy.length * 1000 + (copy[0] ?? 0)
}

export function lastByte(bytes: Uint8Array): number | undefined {
  "use native"
  if (bytes.length === 0) return undefined
  return bytes[bytes.length - 1]
}
