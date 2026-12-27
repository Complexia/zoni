// The function that is not translated leaves the later ones misnumbered: that
// must not hide the diagnostics (a panic, journal E35 review).
// expect: ZT0101
// message: `foo`
export function k(a: Uint8Array): number {
  "use native"
  return a.foo
}
export function f(a: Uint8Array): number {
  "use native"
  return f(a)
}
