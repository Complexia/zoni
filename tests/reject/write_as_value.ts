// An assignment to an element is a statement: its value is the number
// assigned, not the byte stored.
// expect: ZT0101
export function f(out: Uint8Array): number {
  "use native"
  const x = (out[0] = 300)
  return x
}
