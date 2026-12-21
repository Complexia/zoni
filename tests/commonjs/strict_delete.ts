// expect: ZT0001
// message: `delete` of a plain name
// node: Delete of an unqualified identifier in strict mode.
// And `delete` of a name, also inside a non-native function.
"use strict"
function g(): void {
  var a = 1
  delete a
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
