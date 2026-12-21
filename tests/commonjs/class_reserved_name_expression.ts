// expect: ZT0001
// message: a class cannot be named `eval`
// node: 'eval' and 'arguments' cannot be used as a binding identifier in strict mode
// So is the name of a class expression.
const C = class eval {}

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, C }
