// A namespace that holds only types is erased entirely, exported or not,
// so it does not make the file an ES module: it runs as sloppy CommonJS,
// where a parameter name may repeat.
// run: f 2 3
export namespace N { export type T = number }
export namespace A.B { export interface I { a: number } }
namespace M { export namespace Inner { type U = string } }

function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
