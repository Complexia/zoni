// expect: ZT0001
// message: `export { T }` names `T`
// node: Export 'T' is not defined in module
// `export { T }` stays after type stripping, which cannot know that `T` is
// only a type. The file is an ES module, which does not declare `T`.
type T = number
export { T }
function f(x: number): number {
  "use native"
  return x + 1
}
