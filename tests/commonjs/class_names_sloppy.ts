// `await` is reserved only with the module goal, so a sloppy CommonJS file
// can name a class `await`; the class is strict, the file is not.
// run: f 2 3
class await {}
const C = class {}

function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, await: await, C }
