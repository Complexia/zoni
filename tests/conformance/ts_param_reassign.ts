// A parameter that is only ever assigned integers still takes any double on
// entry (fifth review, journal E21). Lowering used to retype it to an
// integer, so `clamp(0.5)` was rejected by every native build and
// `g(0.5)` trapped.
export function clamp(x: number): number {
  "use native"
  if (x > 255) x = 255
  return x
}

function g(x: number): number {
  "use native"
  const y = x * 2
  x = 1
  return y
}

export function viaG(n: number): number {
  "use native"
  return g(0.5) + n
}
