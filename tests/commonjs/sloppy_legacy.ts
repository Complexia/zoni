// In sloppy CommonJS without an `import` or `export` statement, legacy
// octal escapes, a decimal literal with a leading zero, `delete` of a name,
// HTML-like comments and reserved words as names are allowed.
// run: f 2 3
var s = "\1\8"
var d = 08
var a = 1
delete a
var x = 1 <!-- a comment
function g(static: number): number {
  yield: for (;;) break yield
  return static
}
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
