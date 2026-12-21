// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// Type stripping erases every statement before `"use strict"` here, so
// Node sees it first, as a directive: the file is strict mode code.
type T = number
interface I { a: T }
declare const q: number
declare function d(): void
declare module "zz" {}
namespace N { export type U = number }
export type { T as V }
"use strict"

function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
