// A `@case` line with fewer arguments than parameters. `zoni diff` used to
// panic in the interpreter ("unbound local"); it now reports the case.
export function f(x: number, y: number): number {
  "use native"
  return x + y
}
// @case f 1
