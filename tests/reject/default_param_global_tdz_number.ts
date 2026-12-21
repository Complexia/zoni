// expect: ZT0203
// The same with `Number.EPSILON` and a parameter `Number`.
function g(y = Number.EPSILON, Number = 1): number {
  "use native"
  return y + Number
}

export function t(p: number): number {
  "use native"
  return g(undefined, p)
}
