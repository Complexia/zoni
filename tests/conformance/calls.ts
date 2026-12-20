// Calls between native functions, recursion and booleans.

function isDigit(b: number): boolean {
  "use native"
  return b >= 48 && b <= 57
}

export function parseDecimal(bytes: Uint8Array): number | undefined {
  "use native"
  if (bytes.length === 0) return undefined
  let n = 0
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i]
    if (!isDigit(b ?? 0)) return undefined
    n = n * 10 + (b ?? 0) - 48
  }
  return n
}

// @numbers fib 0 1 2 3 10 15 -1 0.5 NaN
export function fib(n: number): number {
  "use native"
  if (n < 2) return n
  return fib(n - 1) + fib(n - 2)
}

// @numbers gcd 0 1 2 12 18 35 -4 1000000007 4294967296
export function gcd(a: number, b: number): number {
  "use native"
  while (b !== 0) {
    const t = a % b
    a = b
    b = t
  }
  return a
}

export function both(a: boolean, b: boolean): boolean {
  "use native"
  return (a || b) && !(a && b)
}
