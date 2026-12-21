// Near misses of JavaScript's early errors, all valid: Zoni must accept
// them. A block may redeclare a name of an enclosing block or a parameter,
// a loop body may redeclare its head's name, overload signatures are not
// declarations at run time, and `var` may repeat at the top level.

export function inner(x: number): number {
  "use native"
  {
    let x = 2
    if (x > 100) return 0
  }
  if (x > 0) {
    const x = 9
    return x
  }
  return x
}

export function loopBody(n: number): number {
  "use native"
  let s = 0
  for (let i = 0; i < 3; i++) {
    const i2 = i * 2
    {
      let i = i2
      s += i
    }
  }
  return s + n
}

export function over(x: number): number
export function over(x: number): number {
  "use native"
  return x * 2
}

// A parameter named like a function it does not call.
function g(x: number): number {
  "use native"
  return x + 1
}

export function notCalled(g: number): number {
  "use native"
  return g * 3
}

export function callsG(x: number): number {
  "use native"
  return g(x)
}

var v = 1
var v = 2
