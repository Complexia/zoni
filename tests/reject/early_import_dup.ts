// expect: ZT0001
// An imported binding and a declaration of the same name.
import { g } from "./elsewhere.js"

export function f(x: number): number {
  "use native"
  return x + 1
}

function g(): number { return 1 }
