// expect: ZT0401
// message: cannot parse the `decreases` clauses as a list of expressions
// message: a loop states at most one `decreases` measure
// message: a function states at most one `decreases` measure
// message: a `decreases` directive must come first in a loop body
// Measures that cannot be read: not an expression list, empty, stated
// twice, or after the loop body's first statement. None is ignored.
export function unparsable(n: number): number {
  "use native"
  "decreases n +"
  return n
}

export function empty(n: number): number {
  "use native"
  let i = n
  while (i < 0) {
    "decreases"
    i++
  }
  return i
}

export function twice(n: number): number {
  "use native"
  let i = n
  while (i > 0) {
    "decreases i"
    "decreases i, 0"
    i--
  }
  return i
}

export function twiceOnFunction(n: number): number {
  "use native"
  "decreases n"
  "decreases n, 0"
  return n
}

export function late(n: number): number {
  "use native"
  let i = n
  while (i > 10) {
    i--
    "decreases i"
  }
  return i
}
