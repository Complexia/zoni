// Measures (journal E32) together with the return conditions of inlined
// calls (E34).
// Never returns.
function spin(n: number): number {
  "use native"
  while (n === n) {}
  return 0
}
// The loop runs only after `spin` returned, so its measure is proved; a
// strict build still says that the function may not terminate.
// expect afterSpin: proved
export function afterSpin(n: number): number {
  "use native"
  let i = 10
  const k = spin(3)
  while (i !== 0) {
    "decreases i"
    i = i + 1
  }
  return k
}
function drop(n: number): number {
  "use native"
  "requires n >= 1 && n <= 1000 && Math.floor(n) === n"
  return n - 1
}
// The measure decreases through an inlined call.
// expect viaCall: proved
export function viaCall(n: number): number {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  let i = n
  while (i > 0) {
    "invariant i >= 0 && i <= 1000 && Math.floor(i) === i"
    "decreases i"
    i = drop(i)
  }
  return i
}
// It does not where the call is skipped.
// expect skippedCall: refuted
export function skippedCall(n: number): number {
  "use native"
  "requires n >= 0 && n <= 1000 && Math.floor(n) === n"
  let i = n
  while (i > 0) {
    "invariant i >= 0 && i <= 1000 && Math.floor(i) === i"
    "decreases i"
    i = i > 500 ? drop(i) : i
  }
  return i
}
