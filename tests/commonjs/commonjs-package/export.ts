// expect: ZT0001
// message: a CommonJS file
// node: Unexpected token 'export'
// With `"type": "commonjs"`, an `export` statement is a SyntaxError.
export function f(x: number): number {
  "use native"
  return x + 1
}
