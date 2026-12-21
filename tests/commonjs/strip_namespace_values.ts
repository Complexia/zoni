// expect: ZT0001
// message: a namespace that holds values
// node: TypeScript namespace declaration is not supported in strip-only mode
// a namespace that holds values,
namespace N { export const a = 1 }
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
