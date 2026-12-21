// None of these `"use strict"`s is a directive after type stripping: an
// escaped one does not count, a parenthesized one is an expression that
// ends the directive prologue, and so does an overload's implementation.
// The file is sloppy CommonJS, where a parameter name may repeat.
// run: f 2 3
type T = number
"use\x20strict"
;("use strict")
function o(): void
function o() {}
"use strict"

function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
