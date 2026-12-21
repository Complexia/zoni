// Type-only exports are erased, overload signatures too, so none of these
// is a missing or repeated export.
// run: f 2
type T = number
export type { T }
export { type T as U }
export type V = T
export function g(): void
export function g() {}
export function f(x: number): number {
  "use native"
  return x + 1
}
