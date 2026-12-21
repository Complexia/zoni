// A type-only import is erased, so Node still runs this file as CommonJS:
// repeated parameter names are allowed.
// run: f 7 8
import type { Missing } from "./does-not-exist.js"

function f(x: number, x: number): number {
  "use native"
  return x * 2
}

module.exports = { f }
