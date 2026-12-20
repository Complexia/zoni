// JavaScript throws a ReferenceError here; Zoni rejects it statically.
// expect: ZT0203
export function f(x: number): number {
  "use native"
  if (x > 0) {
    const y = z + 1
    const z = 2
    return y
  }
  return x
}
