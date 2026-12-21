// expect: ZT0001
// message: `static` cannot be declared in strict mode code
// node: `static` cannot be used as an identifier in strict mode
// Type stripping's parser (swc) reads a body as strict mode code when its
// first statement starts with the token `"use strict"`, even if that is not a
// directive (`"use strict" + ""`), and then rejects reserved words as names.
"use strict" + ""
var static = 1
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
