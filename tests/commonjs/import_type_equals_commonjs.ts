// `import type .. = require(..)` is erased, so it does not make the file an
// ES module: it runs as sloppy CommonJS, where a parameter name may repeat.
// run: f 2 3
import type fs = require("fs")

function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
