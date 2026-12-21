// expect: ZT0203
// The same with `Number.MAX_SAFE_INTEGER` and a local `Number`.
export function n(x: number): number {
  "use native"
  const a = Number.MAX_SAFE_INTEGER
  const Number = 5
  return a + Number + x
}
