// expect: ZT0001
// message: HTML-like comment
// node: Legacy comments cannot be used in module code
// An HTML-like comment is not allowed in a module, nor where type stripping
// parses the file as one.
import type { Missing } from "./does-not-exist.js"
var x = 1 <!-- a comment
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
