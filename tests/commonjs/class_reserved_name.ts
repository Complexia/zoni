// expect: ZT0001
// message: a class cannot be named `yield`
// node: `yield` cannot be used as an identifier in strict mode
// A class, its name included, is strict mode code even in sloppy CommonJS,
// so it cannot be named with a word reserved in strict mode.
class yield {}

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
