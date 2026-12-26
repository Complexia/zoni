// expect: ZT0101
// message: a `requires`, `ensures` or `decreases` clause on a function with a default parameter
// A function's measure speaks of the arguments on entry, before the default
// applies, as `requires` does. Any spacing after the word counts (a tab
// after `requires` used to slip past this rule, journal E32).
export function f(n: number, k = 1): number {
  "use native"
  "decreases	n"
  return n + k
}

export function g(n: number, k = 1): number {
  "use native"
  "requires	n > 0"
  return n + k
}
