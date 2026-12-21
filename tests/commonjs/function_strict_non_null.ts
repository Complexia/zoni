// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// In a function body, `"use strict"!` after the `"use native"` directive
// and an erased statement is a directive too.

function f(x: number, x: number): number {
  "use native"
  type T = number
  "use strict"!
  return x + 1
}

module.exports = { f }
