// expect: ZT0001
// message: `yield` cannot be declared in a file with an `import` or `export` statement
// node: `yield` cannot be used as an identifier in strict mode
// With an `import type`, the parser reads the file as a module: a `declare
// function` cannot be named with a reserved word.
import type { Missing } from "./does-not-exist.js"
declare function yield(): void
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
