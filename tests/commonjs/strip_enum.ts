// expect: ZT0001
// message: an enum
// node: TypeScript enum is not supported in strip-only mode
// Node's type stripping refuses TypeScript that does not erase to JavaScript: an
// enum,
enum E { A }
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
