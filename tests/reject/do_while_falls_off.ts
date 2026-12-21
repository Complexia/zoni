// expect: ZT0303
// The loop's exit is in its step (`while (x < 3)`), so the function can
// reach its end and return `undefined`, which is not a `number`. This was
// accepted, and the native builds returned garbage.
export function f(x: number): number {
  "use native"
  do {
    if (x > 5) return x
    x = x + 1
  } while (x < 3)
}
