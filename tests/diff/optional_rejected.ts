// An exported function with a default parameter that is rejected for
// another reason: only the error is reported, not the ZT0106 warning.
export function f(x: number, y = 7): number {
  "use native"
  return x + y + "s".length
}
