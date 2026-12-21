// expect: ZT0001
// message: the `module` keyword
// node: `module` keyword is not supported. Use `namespace` instead.
// Node's type stripping refuses a namespace declared with `module`, even one
// that holds only types.
module N { export type T = number }
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
