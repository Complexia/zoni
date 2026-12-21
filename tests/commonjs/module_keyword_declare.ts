// expect: ZT0001
// message: the `module` keyword
// node: `module` keyword is not supported. Use `namespace` instead.
// Also with `declare`.
declare module M { }
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
