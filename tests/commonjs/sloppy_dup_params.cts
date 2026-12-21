// `.cts` is always CommonJS.
// run: f 1 5
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
