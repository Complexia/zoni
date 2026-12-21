// expect: ZT0001
// message: `a` is exported twice
// node: Duplicate export of 'a'
// An ES module cannot export a name twice.
export const a = 1
export { a }
function f(x: number): number {
  "use native"
  return x + 1
}
