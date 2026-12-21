// expect: ZT0001
// message: the `module` keyword
// node: `module` keyword is not supported. Use `namespace` instead.
// And exported.
export module N { export type T = number }
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
