// Loops, accumulation and early exit.

export function sum(bytes: Uint8Array): number {
  "use native"
  let total = 0
  for (let i = 0; i < bytes.length; i++) {
    total += bytes[i]
  }
  return total
}

export function indexOf(bytes: Uint8Array, needle: number): number {
  "use native"
  for (let i = 0; i < bytes.length; i++) {
    if (bytes[i] === needle) return i
  }
  return -1
}

export function countWhile(bytes: Uint8Array, limit: number): number {
  "use native"
  let i = 0
  let n = 0
  while (i < bytes.length) {
    if (bytes[i] > limit) break
    if (bytes[i] === 0) { i++; continue }
    n++
    i++
  }
  return n
}

// @numbers doWhile 0 1 2 7 100 -5 0.5 NaN
export function doWhile(n: number): number {
  "use native"
  let k = 0
  do {
    k += 2
  } while (k < n)
  return k
}

export function fnv1a(bytes: Uint8Array): number {
  "use native"
  let h = 2166136261
  for (let i = 0; i < bytes.length; i++) {
    h ^= bytes[i]
    h = (h * 16777619) >>> 0
  }
  return h
}

export function adler32(bytes: Uint8Array): number {
  "use native"
  let a = 1
  let b = 0
  for (let i = 0; i < bytes.length; i++) {
    a = (a + bytes[i]) % 65521
    b = (b + a) % 65521
  }
  return b * 65536 + a
}
