// expect: ZT0202
function helper(x: number): number {
  return x + 1
}
export function f(x: number): number {
  "use native"
  return helper(x)
}
