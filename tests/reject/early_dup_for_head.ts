// expect: ZT0001
// Also in a loop head.
export function f(x: number): number {
  "use native"
  for (let i = 0, i = 1; i < x; ) return i
  return 0
}
