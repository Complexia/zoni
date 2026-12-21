// expect: ZT0001
// message: a `with` statement
// node: The 'with' statement is not supported.
// Type stripping's parser refuses `with`, even in sloppy code.
with ({}) {}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
