// expect: ZT0001
// message: `eval` cannot be declared in a file with an `import` or `export` statement
// node: 'eval' and 'arguments' cannot be used as a binding identifier in strict mode
// Nor `import type x = require(..)`.
import type eval = require("./does-not-exist.js")
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
