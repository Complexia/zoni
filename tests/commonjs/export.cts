// expect: ZT0001
// message: a CommonJS file
// node: Unexpected token 'export'
// A CommonJS file cannot have an `export` statement.
export function f(x: number): number {
  "use native"
  return x + 1
}
