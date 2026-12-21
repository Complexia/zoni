// expect: ZT0001
// message: `yield` cannot be declared in a file with an `import` or `export` statement
// node: Expression expected
// Node's type stripping parses a file with any `import` or `export`
// statement, type-only ones included, as a module, and rejects a strict
// mode reserved word or `await` as a binding, although the stripped file
// then runs as CommonJS.
import type { Missing } from "./does-not-exist.js"

function f(x: number): number {
  "use native"
  let yield = 1
  return x + yield
}

module.exports = { f }
