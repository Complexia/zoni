// expect: ZT0102
// No return type annotation, and the values it returns, a boolean and a
// number, have no common type in the native subset.
export function f(x: number) {
  "use native"
  if (x > 1) return true
  return 1
}
