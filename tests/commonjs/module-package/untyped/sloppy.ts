// The nearest package.json decides, and this one has no "type": the
// file has no module syntax, so it is CommonJS.
// run: f 2 3
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
