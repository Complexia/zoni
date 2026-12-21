// expect: ZT0001
// message: `implements` is a reserved word
// node: Unexpected strict mode reserved word
// A reserved word cannot be referenced either.
type T = number
"use strict"
var q = typeof implements
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
