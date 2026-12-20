// A function with a contract, for `zoni analyze --prove`.

export function abs(x: number): number {
  "use native"
  "requires x === x"
  "ensures result >= 0"
  return x < 0 ? -x : x
}
