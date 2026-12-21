// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// A "use strict" directive makes the CommonJS file strict mode code, where
// repeated parameter names are a SyntaxError.
"use strict"
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
