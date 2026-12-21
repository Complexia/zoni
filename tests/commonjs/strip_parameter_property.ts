// expect: ZT0001
// message: a parameter property
// node: TypeScript parameter property is not supported in strip-only mode
// a parameter property,
class C {
  constructor(public x: number) {}
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
