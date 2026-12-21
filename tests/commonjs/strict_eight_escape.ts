// expect: ZT0001
// message: is not allowed in a string in strict mode code
// node: \8 and \9 are not allowed in strict mode.
// V8 rejects `\8` and `\9` in strict mode code.
type T = number
"use strict"
var s = "\8"
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
