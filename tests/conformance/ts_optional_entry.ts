// An exported function with an optional or default parameter is not an
// entry point of an executable, since an argument that may be `undefined`
// has no command-line form. `zoni check` warns (ZT0106), and `zoni diff`
// tests it only through `g`. `zoni diff` used to abort the whole file.
export function f(x: number, y = 7, z?: number): number {
  "use native"
  return x + y * 10 + (z ?? 0.5) * 100
}

export function g(x: number): number {
  "use native"
  return f(x) + f(x, x) * 2 + f(x, undefined, x) * 3
}
