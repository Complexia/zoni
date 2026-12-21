// expect: ZT0001
// message: `let` cannot be declared
// node: Unexpected token `let`
// `let` cannot name a `let` or `const` even in sloppy mode code.
function f(x: number): number {
  "use native"
  let let = 1
  return x + let
}

module.exports = { f }
