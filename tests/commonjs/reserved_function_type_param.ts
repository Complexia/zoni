// expect: ZT0001
// message: `eval` cannot be declared in a file with an `import` or `export` statement
// node: 'eval' and 'arguments' cannot be used as a binding identifier in strict mode
// Nor the parameters of a function type.
import type { Missing } from "./does-not-exist.js"
type G = (eval: number) => void
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
