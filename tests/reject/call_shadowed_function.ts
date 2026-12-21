// expect: ZT0101
// The parameter `g` hides the function `g`: `g(g)` calls a number, which
// throws a TypeError. Zoni used to call the native `g`.
function g(x: number): number {
  "use native"
  return x + 1
}

export function c(g: number): number {
  "use native"
  return g(g)
}
