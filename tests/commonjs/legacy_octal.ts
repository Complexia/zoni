// expect: ZT0001
// message: the legacy octal literal `010`
// node: Legacy octal literals are not available
// Type stripping's parser rejects a legacy octal literal even in sloppy code.
var o = 010
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
