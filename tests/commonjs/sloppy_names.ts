// Words reserved only in strict mode code can be bound in sloppy CommonJS,
// and top-level function declarations are `var`-like: one may repeat, or
// share its name with a `var`. The ES module versions are rejected
// (tests/reject/early_reserved_*.ts, early_top_level_var.ts,
// early_dup_function.ts).
// run: f 1 2
// run: g 3
// run: h 4
var yield = 3
let static = 1
const eval = 2
var await = 4
function k(): number { return 1 }
function k(): number { return 2 }
var k2 = k() + yield + static + eval + await
function k2(): number { return 0 }

function f(yield: number, let: number): number {
  "use native"
  return yield * 10 + let
}

function g(x: number): number {
  "use native"
  let static = 2
  const implements = 3
  let arguments = 4
  return x + static + implements + arguments
}

function h(n: number): number {
  "use native"
  let s = 0
  for (let yield = 0; yield < n; yield++) s += yield
  return s
}

module.exports = { f, g, h }
