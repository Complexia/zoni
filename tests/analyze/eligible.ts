// Functions the native checker accepts as they are. None has "use native":
// `zoni analyze` checks them as if they had it.

function clamp(x: number, lo: number, hi: number): number {
  return Math.min(Math.max(x, lo), hi)
}

export function readU16(bytes: Uint8Array, i: number): number | undefined {
  const a = bytes[i]
  const b = bytes[i + 1]
  if (a === undefined || b === undefined) return undefined
  return a * 256 + b
}

export const double = (x: number): number => x * 2

export const sumTo = function (n: number): number {
  let s = 0
  for (let i = 0; i < n; i++) {
    s += clamp(i, 0, 100)
  }
  return s
}

export class Bits {
  static rotl(x: number, k: number): number {
    return ((x << k) | (x >>> (32 - k))) >>> 0
  }
}

export default function (x: number): boolean {
  return x > 0
}
