// A `@case` line for a function that has no command-line form.
export function f(x: number, y = 7): number {
  "use native"
  return x + y
}
// @case f 1 2
