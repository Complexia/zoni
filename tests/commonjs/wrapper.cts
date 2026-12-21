// expect: ZT0001
// CommonJS wraps the file in a function with the parameter `require`
// (and `module`, `exports`, `__filename`, `__dirname`), which a `const`
// cannot redeclare.
const require = 1

function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
