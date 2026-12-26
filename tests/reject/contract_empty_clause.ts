// expect: ZT0401
// message: cannot parse the `requires` clause as an expression
// message: cannot parse the `decreases` clauses as a list of expressions
// A contract directive without its clause is an error. (`"requires"` alone
// used to crash the frontend, journal E32.)
export function f(n: number): number {
  "use native"
  "requires"
  return n
}

export function g(n: number): number {
  "use native"
  "decreases"
  return n
}
