// expect: ZT0001
// So does a "use strict" directive of the function itself.
function f(x: number, x: number): number {
  "use native"
  "use strict"
  return x + 1
}

module.exports = { f }
