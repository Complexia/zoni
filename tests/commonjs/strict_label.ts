// expect: ZT0001
// message: `yield` cannot be a label
// node: Unexpected strict mode reserved word
// Nor be a label, a reserved word, in strict mode code.
type T = number
"use strict"
yield: for (;;) break yield
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
