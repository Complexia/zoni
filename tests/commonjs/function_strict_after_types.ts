// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// In a function body too, a `"use strict"` after statements that type
// stripping erases is a directive.
function f(x: number, x: number): number {
  "use native"
  type T = number
  "use strict"
  return x + 1
}

module.exports = { f }
