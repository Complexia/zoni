// expect: ZT0205
// `b` is required: TypeScript rejects the call, and in JavaScript `b`
// would be `undefined`.
function g(a = 1, b: number): number {
  "use native"
  return a + b
}

export function f(x: number): number {
  "use native"
  return g(x)
}
