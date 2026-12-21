// expect: ZT0001
// message: `import x = ..` without `type`
// node: TypeScript import equals declaration is not supported in strip-only mode
// `import x = require(..)`,
import fs = require("fs")
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
