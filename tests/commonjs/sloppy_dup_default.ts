// expect: ZT0001
// message: the parameter `x` is declared twice
// node: Duplicate parameter name not allowed in this context
// Even in sloppy mode code, a parameter list with a default cannot repeat
// a name.
function f(x: number, x = 1): number {
  "use native"
  return x + 1
}

module.exports = { f }
