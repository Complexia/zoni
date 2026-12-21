// A user function named like a generated clone (`f.guarded` is emitted as a
// C identifier): the two must not collide (journal E26).
export function f(x: number): number {
  "use native"
  return x + 1
}

export function f__guarded(x: number): number {
  "use native"
  return x * 100
}

export function f_dguarded(x: number): number {
  "use native"
  return x - 7
}

// @numbers f 0 1 2 -0 0.5
// @numbers f__guarded 0 1 2 -0 0.5
// @numbers f_dguarded 0 1 2 -0 0.5
