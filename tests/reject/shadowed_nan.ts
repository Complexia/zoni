// expect: ZT0201
// `NaN` is this module's binding, not the global NaN.
import { NaN } from "./elsewhere.js"

export function f(x: number): boolean {
  "use native"
  return x === NaN
}
