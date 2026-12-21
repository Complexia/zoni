// expect: ZT0001
// Duplicate parameters are a SyntaxError in strict mode code (modules).
export function f(x: number, x: number): number {
  "use native"
  return x
}
