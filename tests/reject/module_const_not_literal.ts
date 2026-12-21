// expect: ZT0201
// Only literals are read as constants: `K` is computed when the module runs.
const K = Math.max(1, 2)

export function f(x: number): number {
  "use native"
  return x + K
}
