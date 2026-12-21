// expect: ZT0001
// With `"type": "commonjs"`, an `export` statement is a SyntaxError.
export function f(x: number): number {
  "use native"
  return x + 1
}
