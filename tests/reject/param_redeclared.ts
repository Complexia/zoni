// expect: ZT0001
// A `let` in the function body that reuses a parameter's name is a
// SyntaxError in JavaScript. Zoni used to accept it.
export function h(a = 1): number {
  "use native"
  let a = 2
  return a
}
