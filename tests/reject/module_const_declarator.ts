// expect: ZT0201
// Declarators run in order: `f(1)` runs before `X = 3`, so reading `X`
// throws a ReferenceError when the module loads. Zoni used to look only at
// earlier statements and translated `x + X` as `x + 3`.
export function f(x: number): number {
  "use native"
  return x + X
}
const Y = f(1), X = 3
