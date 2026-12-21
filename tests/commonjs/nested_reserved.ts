// expect: ZT0001
// message: `static` cannot be declared in strict mode code
// node: `static` cannot be used as an identifier in strict mode
// The names bound inside non-native functions are checked too.
"use strict"
function g(): number {
  var static = 1
  return 1
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
