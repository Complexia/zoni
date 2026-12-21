// expect: ZT0001
// message: a class expression cannot be named `await`
// node: Expected '{', got 'await'
// Type stripping's parser does not parse a class expression named `await`,
// though a class declaration with that name is valid in sloppy code
// (class_names_sloppy.ts).
const C = class await {}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
