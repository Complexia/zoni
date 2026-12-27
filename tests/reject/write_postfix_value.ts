// expect: ZT0101
export function f(out: Uint8Array): number {
  "use native"
  return out[0]++
}
