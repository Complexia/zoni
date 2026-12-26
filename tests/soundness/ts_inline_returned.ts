// Code after an inlined call runs only if the callee returned (journal
// E34), in TypeScript: a branch of `?:` adds its calls' return condition
// only under its own condition. (TypeScript element reads do not trap, so
// these are stated as `ensures`.)
// expect skippedTernary: refuted
// expect skippedElse: refuted
// expect takenTernary: proved
// expect skippedOr: refuted

// Loops forever unless `x` is an integer from 0 to 10.
function spinUnlessSmall(x: number): number {
  "use native"
  while (!(x >= 0 && x <= 10 && Math.floor(x) === x)) {}
  return x
}

// For `n > 100`, `spinUnlessSmall` is never called and nothing bounds `n`.
export function skippedTernary(n: number): number {
  "use native"
  "ensures result <= 10"
  return n > 100 ? n : spinUnlessSmall(n)
}

// The same with the call in the other branch.
export function skippedElse(n: number): number {
  "use native"
  "ensures result <= 10"
  return n <= 100 ? spinUnlessSmall(n) : n
}

// Both branches bound the result: the call's return, and the constant.
export function takenTernary(n: number): number {
  "use native"
  "ensures result >= 0 && result <= 10"
  return n > 100 ? 0 : spinUnlessSmall(n)
}

// `||` runs its right side only when the left is false.
export function skippedOr(n: number): number {
  "use native"
  "ensures result <= 10"
  const big = n > 100 || spinUnlessSmall(n) < 0
  return n
}
