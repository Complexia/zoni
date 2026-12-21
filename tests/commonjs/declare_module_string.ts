// A `declare module` with a string name is an ambient module declaration,
// which type stripping erases.
// run: f 2 3
declare module "m" { export const a: number }
declare namespace N { export const b: number }
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
