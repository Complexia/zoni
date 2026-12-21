// expect: ZT0001
// A `var` in a block or a loop head is declared at the top level, where it
// clashes with a `let` or `const` of the same name. The CommonJS version is
// tests/commonjs/block_var_let.ts.
export function f(x: number): number {
  "use native"
  return x + 1
}

let a = 1
{ var a = 2 }
const i = 1
for (var i = 0; i < 1; i++) {}
