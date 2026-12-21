// Module-level `const` bindings of number and boolean literals, read by
// native functions as the literal. This module imports nothing and runs no
// code before its constants, so even a function declaration (callable
// before the rest of the module runs) always sees them initialized.

const CHAR_0 = 48
const CHAR_9 = 57
const CHAR_A = 65
const NEG_ZERO = -0
const TENTH = 0.1
const HUGE: number = 1e300
const HEX = 0xff
const DEBUG = false
const STRICT: boolean = true
const MINUS_ONE = -1
// Several declarators: each earlier initializer is a literal or a function
// value, which runs no code.
const LOW = 1, WIDTH = (): number => 2, HIGH = 2

// hono's `parseIPv6HexCode`, as a function declaration.
export function hexDigit(code: number): number {
  "use native"
  if (code >= CHAR_0 && code <= CHAR_9) return code - CHAR_0
  if (code >= CHAR_A && code <= CHAR_A + 5) return code - CHAR_A + 10
  return MINUS_ONE
}

// -0 stays -0: `1 / NEG_ZERO` is -Infinity.
export function signOfZero(x: number): number {
  "use native"
  return x === 0 ? 1 / NEG_ZERO : x * NEG_ZERO
}

// A fractional constant is not an integer.
export function tenths(x: number): number {
  "use native"
  return x * TENTH + HUGE / HUGE
}

export function between(x: number): boolean {
  "use native"
  return LOW <= x && x <= HIGH
}

export function masked(x: number): number {
  "use native"
  return x & HEX
}

export function flags(x: number): boolean {
  "use native"
  return (DEBUG || x > 0) && STRICT
}

// A local of the same name shadows the constant.
export function shadow(x: number): number {
  "use native"
  const HEX = 1
  return x + HEX
}

// In contracts too.
export function atLeastZero(code: number): number {
  "use native"
  "ensures result >= MINUS_ONE"
  const d = hexDigit(code)
  return d
}

// Declared after the function that reads it: the function declaration is
// hoisted, but nothing in this module can call it before `LATE` is set.
export function late(x: number): number {
  "use native"
  return x + LATE
}

const LATE = 2.5
