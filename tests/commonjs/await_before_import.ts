// swc reads the code before a file's first `import` or `export` statement
// as a script, where `await` is a name, and accepts `await` in a `declare`
// declaration after it. (Its strict mode errors it reports in all of the
// file, see `strict_before_import.ts`.) In a function, `await` followed by
// an operator is parsed as an `await` expression, so it is parenthesized
// (see `await_expression_in_function.ts`).
// run: f 2
var await = 1
function g(await: number): number {
  return await
}
function f(await: number): number {
  "use native"
  return (await) + 1
}
import type { T } from "./does-not-exist.js"
declare function h(await: number): void
declare namespace N {
  const await: number
}

module.exports = { f, g }
