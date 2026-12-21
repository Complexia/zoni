// expect: ZT0001
// message: `eval` cannot be declared in strict mode code
// node: 'eval' and 'arguments' cannot be used as a binding identifier in strict mode
// Nor can an overload signature, nor its parameters.
"use strict"
function g(eval: number): void
function g(): void {}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
