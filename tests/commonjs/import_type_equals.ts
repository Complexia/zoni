// expect: ZT0001
// message: `yield` cannot be declared in a file with an `import` or `export` statement
// node: Expression expected
// `import type .. = require(..)` is an import statement: type stripping
// parses the file as a module, which rejects a binding named `yield`,
// although the stripped file runs as CommonJS.
import type fs = require("fs")

function f(x: number): number {
  "use native"
  let yield = x
  return yield + 1
}

module.exports = { f }
