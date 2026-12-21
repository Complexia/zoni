// expect: ZT0203
// `a`'s default reads `b` before `b` is bound: a ReferenceError in
// JavaScript when `a` is left out.
export function f(a = b, b = 1): number {
  "use native"
  return a + b
}
