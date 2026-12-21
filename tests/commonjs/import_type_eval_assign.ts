// expect: ZT0001
// message: `eval` cannot be assigned to
// node: The left-hand side of an assignment expression must be a variable or a property access.
// Nor can `eval` be assigned to.
import type { Missing } from "./does-not-exist.js"
function g(): void {
  eval = () => 1
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
