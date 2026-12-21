// expect: ZT0201
// This module imports values from another one, which may import it back
// and call `f` before `K` is initialized (an import cycle). A function
// declaration therefore cannot read `K`.
import { other } from "./elsewhere.js"

const K = 2

export function f(x: number): number {
  "use native"
  return x + K
}

export const g = other
