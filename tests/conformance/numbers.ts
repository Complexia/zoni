// JavaScript number semantics: NaN, -0, infinities, fmod, ToInt32.

export function divide(a: number, b: number): number {
  "use native"
  return a / b
}

export function remainder(a: number, b: number): number {
  "use native"
  return a % b
}

export function mixed(a: number, b: number): number {
  "use native"
  return (a | 0) + (b >>> 0) - (a ^ b) + (~a) + (a << b) + (a >> b)
}

export function negZero(a: number): number {
  "use native"
  return 1 / (a * -1)
}

export function truthy(a: number): boolean {
  "use native"
  if (a) return true
  return false
}

export function clamp(x: number, lo: number, hi: number): number {
  "use native"
  return Math.min(Math.max(x, lo), hi)
}

export function floorDiv(a: number, b: number): number {
  "use native"
  return Math.floor(a / b) + Math.trunc(a / b) + Math.abs(a - b)
}

export function constants(a: number): number {
  "use native"
  if (a > Number.MAX_SAFE_INTEGER) return Infinity
  if (a !== a) return -1
  return NaN
}

export function ternary(a: number, flag: boolean): number {
  "use native"
  return flag && a > 0 ? a : -a
}
