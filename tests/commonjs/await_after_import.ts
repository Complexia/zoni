// expect: ZT0001
// message: `await` cannot be declared in a file with an `import` or `export` statement
// node: `await` cannot be used as an identifier in an async context
// After the first `import` or `export` statement, `await` cannot be a
// name, also in a type.
import type { T } from "./does-not-exist.js"
type F = (await: number) => void
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
