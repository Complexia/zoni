// swc checks an index signature's parameter only from the file's first
// `import` or `export` statement on, unlike the names that declarations
// bind (see `strict_before_import.ts`).
// run: f 2
type T = { [yield: string]: number }
interface I { [package: string]: number }
function g(): void {
  type U = { [static: string]: number }
}
import type { X } from "./does-not-exist.js"
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, g }
