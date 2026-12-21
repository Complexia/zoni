// A CommonJS file with a "use strict" directive is strict mode code, but
// its top level is still a function body: a function declaration and a
// `var` of the same name (or two function declarations) are allowed. The
// ES module version is tests/reject/early_top_level_var.ts.
// run: f 1
"use strict"
function h(): number { return 1 }
var h = 2
function k(): number { return 1 }
function k(): number { return 2 }

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
