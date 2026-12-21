// Parentheses stay after type stripping, so `("use strict" as any)` and
// `("use strict")!` are expressions, not directives: the file is sloppy
// CommonJS, where a parameter name may repeat.
// run: f 2 3
("use strict" as any)
;("use strict")!
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
