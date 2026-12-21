// expect: ZT0001
// A `let` and a function declaration of the same name clash in CommonJS too.
let h = 1
function h(): number { return 1 }

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
