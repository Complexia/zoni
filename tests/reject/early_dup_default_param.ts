// expect: ZT0001
// Also when one has a default.
function f(x: number, x = 1): number {
  "use native"
  return x
}

export function t(x: number): number {
  "use native"
  return f(x)
}
