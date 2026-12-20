// `a || b` on numbers returns an operand, not a boolean.
// expect: ZT0301
export function f(a: number, b: number): boolean {
  "use native"
  return a || b
}
