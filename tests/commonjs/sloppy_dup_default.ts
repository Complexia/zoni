// expect: ZT0001
// Even in sloppy mode code, a parameter list with a default cannot repeat
// a name.
function f(x: number, x = 1): number {
  "use native"
  return x + 1
}

module.exports = { f }
