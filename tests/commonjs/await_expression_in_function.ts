// expect: ZT0001
// message: is an `await` expression to Node's type stripping
// node: await isn't allowed in non-async function
// Even in sloppy CommonJS, swc parses `await` followed by an operator or
// `(` in a function as an `await` expression (at the top level, `var y =
// await + 1` is fine).
function g(await: number): number {
  return await + 1
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, g }
