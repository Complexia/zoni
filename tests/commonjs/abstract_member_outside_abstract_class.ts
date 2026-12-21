// expect: ZT0001
// message: an abstract member is only allowed in an abstract class
// node: Abstract methods can only appear within an abstract class
// swc refuses an abstract property or method in a class that is not
// abstract (an abstract `accessor` field it accepts).
class A {
  abstract x: number
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, A }
