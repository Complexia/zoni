// expect: ZT0001
// message: `default` is exported twice
// node: Identifier '.default' has already been declared
// Nor have two default exports.
export default 1
export default 2
function f(x: number): number {
  "use native"
  return x + 1
}
