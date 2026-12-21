// expect: ZT0101
// Only a `number` parameter can be optional: `boolean | undefined` is
// outside the native subset.
export function f(x: number, flag?: boolean): number {
  "use native"
  return x
}
