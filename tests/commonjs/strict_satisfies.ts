// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// So is `"use strict" satisfies string`, also after an erased statement.
type T = number
"use strict" satisfies string
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
