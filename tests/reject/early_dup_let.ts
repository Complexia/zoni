// expect: ZT0001
// `let y` twice in one block is a SyntaxError.
export function f(x: number): number {
  "use native"
  let y = 1
  let y = 2
  return x + y
}
