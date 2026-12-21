// expect: ZT0001
// message: `eval` cannot be declared in strict mode code
// node: 'eval' and 'arguments' cannot be used as a binding identifier in strict mode
// Type stripping's parser checks the names that TypeScript-only declarations
// bind, in strict mode code, although it then erases them.
"use strict"
declare const eval: any
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
