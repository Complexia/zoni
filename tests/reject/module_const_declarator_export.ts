// expect: ZT0201
// The same through `export const`.
export function f(x: number): number {
  "use native"
  return x + X
}
export const Y = f(1), X = 3
