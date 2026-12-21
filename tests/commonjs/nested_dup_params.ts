// expect: ZT0001
// message: the parameter `a` is declared twice
// node: Duplicate parameter name not allowed in this context
// So are the parameter lists of non-native functions.
"use strict"
const g = function (a: number, a: number): number {
  return a
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
