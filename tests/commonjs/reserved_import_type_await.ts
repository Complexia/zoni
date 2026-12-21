// expect: ZT0001
// message: `await` cannot be declared in a file with an `import` or `export` statement
// node: Expected ',', got 'await'
// Nor a type-only default import named `await`.
import type await from "./does-not-exist.js"
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
