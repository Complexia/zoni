// Type stripping's parser does not check the names of type aliases,
// interfaces, type parameters and `declare namespace`s, nor of type-only
// import specifiers without `as`, nor object-pattern shorthands; the file
// is still sloppy CommonJS once they are erased.
// run: f 2 3
import type { static } from "./does-not-exist.js"
type yield = number
interface implements {}
type F<yield> = yield
declare namespace package {}
var { arguments } = {} as any
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
