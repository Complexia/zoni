// expect: ZT0001
// message: `yield` cannot be an index signature's parameter in strict mode code
// node: Expression expected
// swc parses an index signature's parameter as a name, also in a type.
"use strict"
type T = { [yield: string]: number }
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
