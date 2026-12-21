// expect: ZT0201
// A destructuring default runs code, even when the value is a literal:
// `f(1)` runs before `X` is initialized.
export function f(x: number): number {
  "use native"
  return x + X
}
const { a = f(1) }: { a?: number } = 0 as {}
const X = 3
