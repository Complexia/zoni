// expect: ZT0001
// In a module a function declaration is lexical: `var g` beside it is a
// SyntaxError, so the module never loads and `f` never runs.
export function f(x: number): number {
  "use native"
  return x + 1
}

function g(): number { return 1 }
var g = 3
