// Functions the native checker rejects, each for known reasons.

import { helper } from "./elsewhere"

const TABLE = [1, 2, 3]

// The type `string`.
export function greet(name: string): number {
  return name.length
}

// No return type annotation, and the return type it would need,
// `boolean | undefined`, is outside the subset. Nothing else.
export function inferred(x: number) {
  if (x > 0) return true
}

// Two blockers of its own: an optional `boolean` parameter and a template
// string.
export function label(x: number, unit?: boolean): number {
  const s = `${x}`
  return x
}

// No blocker of its own: it calls `inferred`, which is not eligible.
export function viaCallee(x: number): number {
  return inferred(x) ? 1 : 2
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

// A default parameter whose type, from the default, is `boolean`.
export function withDefault(x: number, on = true): number {
  return on ? x : 0
}

const STEP = 3

// A function declaration can run before `STEP` is initialized: this module
// imports another one, which could import it back and call it first.
export function earlyConst(x: number): number {
  return x + STEP
}
