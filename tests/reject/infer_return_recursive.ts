// expect: ZT0102
// The return type would depend on itself, which TypeScript cannot infer
// either.
export function fact(n: number) {
  "use native"
  if (n <= 1) return 1
  return n * fact(n - 1)
}
