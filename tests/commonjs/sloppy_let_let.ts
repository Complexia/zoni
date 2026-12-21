// expect: ZT0001
// `let` cannot name a `let` or `const` even in sloppy mode code.
function f(x: number): number {
  "use native"
  let let = 1
  return x + let
}

module.exports = { f }
