// expect: ZT0001
// message: an angle-bracket type assertion
// node: The angle-bracket syntax for type assertions
// and an angle-bracket type assertion.
var y = <number>1
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
