// expect: ZT0001
// message: `h` is declared with `var` or as a function and also as a `let`, `const` or `class`
// node: Identifier 'h' has already been declared
// A `let` and a function declaration of the same name clash in CommonJS too.
let h = 1
function h(): number { return 1 }

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
