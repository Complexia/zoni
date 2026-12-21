// expect: ZT0101
// expect-not: ZT0001
// Repeating a `var`, also in a loop head, or a parameter's name with `var`
// is valid JavaScript: `var` is rejected as unsupported, not as an early
// error.
export function f(x: number): number {
  "use native"
  var a = 1
  var a = 2
  return a + x
}

export function g(x: number): number {
  "use native"
  for (var i = 0, i = 1; i < 2; i++) x += i
  return x
}

export function h(x: number): number {
  "use native"
  var x = 2
  return x
}
