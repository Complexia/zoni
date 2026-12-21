// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// `"use strict" as any` is a directive once its type is stripped (only
// whitespace is left after the string), so the file is strict mode code.
"use strict" as any
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
