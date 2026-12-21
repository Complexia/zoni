// expect: ZT0101
// A clause speaks of the arguments on entry, before the default applies.
export function f(x: number, k = 2): number {
  "use native"
  "ensures result === x * k"
  return x * k
}
