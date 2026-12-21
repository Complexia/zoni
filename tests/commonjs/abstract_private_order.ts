// expect: ZT0001
// message: 'private' modifier cannot be used with 'abstract' modifier
// node: Expected * for generator
// swc accepts `private abstract`, but not `abstract private`.
abstract class A {
  abstract private x: number
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, A }
