// `"type": "commonjs"`.
// run: f 2 9
function f(x: number, x: number): number {
  "use native"
  return x - 1
}

module.exports = { f }
