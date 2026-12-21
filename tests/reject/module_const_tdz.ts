// expect: ZT0201
// Top-level code calls `f` before `K` is initialized, which throws a
// ReferenceError in JavaScript. A native `f` must not read `K` as 2.
export function f(x: number): number {
  "use native"
  return x + K
}

export const early = f(1)

const K = 2
