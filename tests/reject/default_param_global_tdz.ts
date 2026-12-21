// expect: ZT0203
// The parameter `Math` hides the global, and is in its temporal dead zone
// while `y`'s default runs: a ReferenceError in JavaScript. Zoni used to
// call the builtin `Math.abs`.
function f(y = Math.abs(-2), Math = 1): number {
  "use native"
  return y + Math
}

export function t(p: number): number {
  "use native"
  return f(undefined, p)
}
