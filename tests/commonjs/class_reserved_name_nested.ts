// expect: ZT0001
// message: a class cannot be named `implements`
// node: `implements` cannot be used as an identifier in strict mode
// The name of a class declared inside a function is strict mode code too.
function g() {
  class implements {}
  return implements
}

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, g }
