// expect: ZT0001
// A `var` in a block or a loop head belongs to the top level, where it
// clashes with a `let` or `const` of the same name.
let a = 1
{ var a = 2 }
const i = 1
for (var i = 0; i < 1; i++) {}

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
