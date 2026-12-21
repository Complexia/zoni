// No import or export: Node runs this file as CommonJS, in sloppy mode,
// where a function with simple parameters may repeat a parameter name (the
// last one wins). The ES module version is tests/reject/early_dup_param.ts.
// run: f 1 5
// run: t 6
// run: u 3
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

// Optional parameters are simple once types are stripped.
function g(a: number, b: number, a?: number): number {
  "use native"
  const c = a
  return c === undefined ? b : c * 10 + b
}

// A native call may leave out the last `a`, which is then `undefined`.
function t(x: number): number {
  "use native"
  return g(x, 1)
}

function u(x: number): number {
  "use native"
  return g(1, x, 4)
}

module.exports = { f, g, t, u }
