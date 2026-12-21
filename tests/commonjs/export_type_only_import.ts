// expect: ZT0001
// message: `export { Missing }` names `Missing`
// node: Export 'Missing' is not defined in module
// Nor a type-only import, nor a `declare` declaration.
import type { Missing } from "./does-not-exist.js"
export { Missing }
function f(x: number): number {
  "use native"
  return x + 1
}
