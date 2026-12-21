// But only V8 rejects repeated parameter names, and for V8 a
// `"use strict" + ""` statement is not a directive: this file runs as sloppy
// CommonJS.
// run: f 2 3
"use strict" + ""
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
