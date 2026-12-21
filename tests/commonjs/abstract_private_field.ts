// expect: ZT0001
// message: an abstract `accessor` field cannot have a private name
// node: 'abstract' modifier cannot be used with a private identifier
// swc accepts an abstract method with a private name, not an abstract field
// or `accessor` field with one.
abstract class A {
  abstract accessor #x: number
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, A }
