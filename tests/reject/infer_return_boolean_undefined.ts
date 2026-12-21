// expect: ZT0102
// It returns `true` or, at its end, `undefined`: `boolean | undefined` is
// outside the native subset.
export function f(x: number) {
  "use native"
  if (x > 0) return true
}
