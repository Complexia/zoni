// expect: ZT0001
// message: `yield` cannot be declared in a file with an `import` or `export` statement
// node: `yield` cannot be used as an identifier in strict mode
// swc reports strict mode errors before the first `import` or `export`
// statement too (unlike `await`, see `await_before_import.ts`).
var yield = 1
import type { T } from "./does-not-exist.js"
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
