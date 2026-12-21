// expect: ZT0101
// Only a `number` parameter can have a default: `flag` is a `boolean`.
export function g(x: number, flag = true): number {
  "use native"
  return x
}
