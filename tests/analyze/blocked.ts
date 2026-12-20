// Functions the native checker rejects, each for known reasons.

import { helper } from "./elsewhere"

const TABLE = [1, 2, 3]

// The type `string`.
export function greet(name: string): number {
  return name.length
}

// A missing return type annotation, and nothing else.
export function inferred(x: number) {
  return x + 1
}

// Two blockers of its own: an optional parameter and a template string.
export function label(x: number, unit?: number): number {
  const s = `${x}`
  return x
}

// No blocker of its own: it calls `inferred`, which is not eligible.
export function viaCallee(x: number): number {
  return inferred(x) * 2
}

// A closure.
export const adder = (x: number): number => {
  const f = (y: number): number => x + y
  return f(1)
}

// An imported function and a module-level constant.
export function useOutside(x: number): number {
  const a = helper(x)
  const b = TABLE[0]
  return a + b
}

export class Counter {
  count: number
  // Constructors are counted, not analyzed.
  constructor() {
    this.count = 0
  }
  // `this`.
  increment(): number {
    this.count += 1
    return this.count
  }
}

// Overload signatures have no body and are not candidates.
export function over(x: number): number
export function over(x: boolean): number
export function over(x: number | boolean): number {
  return 0
}

// `let` bindings are not candidates.
let notACandidate = (x: number): number => x

// Typed by its variable's annotation, not its own.
export const typed: (x: number) => number = (x) => x + 1

// A default parameter (its type comes from the default).
export function withDefault(x: number, k = 2): number {
  return x * k
}
