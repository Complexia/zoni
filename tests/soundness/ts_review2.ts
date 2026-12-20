// Findings from the second adversarial review (docs/JOURNAL.md, E11).
// expect doWhileExit: refuted
// expect doWhileNoBreak: refuted
// expect doWhileProved: proved
// expect callerPastExact: refuted
// expect shadowedUndefined: refuted
// expect twoClauses: refuted 1
// expect twoInvariants: refuted 1

// The lowered `do … while` leaves through a `break` in the loop step; the
// code after it is reachable.
export function doWhileExit(n: number): number {
  "use native"
  "ensures result === 1"
  let i = 0
  do {
    "invariant i >= 0 && i <= 3"
    i++
  } while (i < 3)
  return 0
}

export function doWhileProved(n: number): number {
  "use native"
  "ensures result === 3"
  let i = 0
  do {
    "invariant i >= 0 && i <= 2"
    i++
  } while (i < 3)
  return i
}

export function doWhileNoBreak(n: number): boolean {
  "use native"
  "ensures result"
  let go = true
  do {
    go = !go
  } while (go)
  return false
}

// The callee proved its ensures in IEEE arithmetic; the caller must not
// assume it with exact integers past 2^53.
function addSix(x: number): number {
  "use native"
  "requires x >= 0"
  "ensures result === x + 6"
  return x + 6
}

export function callerPastExact(): number {
  "use native"
  "ensures result === 9007199254740992"
  return addSix(9007199254740992)
}

// A local named `undefined` is not the global.
export function shadowedUndefined(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures result !== undefined"
  const x = bytes[0]
  const undefined = 7
  if (x === undefined) return 0
  return x
}

// A counterexample refutes only the clause it actually violates.
export function twoClauses(bytes: Uint8Array): number {
  "use native"
  "ensures result >= 0"
  "ensures result === 12345"
  let s = 0
  for (let i = 0; i < bytes.length; i++) {
    "invariant i >= 0 && i <= bytes.length"
    s = s + bytes[i]
  }
  return s
}

// An input that breaks an invariant on entry does not refute its preservation.
export function twoInvariants(bytes: Uint8Array): number {
  "use native"
  let s = 0
  for (let i = 0; i < bytes.length; i++) {
    "invariant i >= 0 && i <= bytes.length"
    "invariant s >= 0"
    "invariant s === 7"
    s = s + bytes[i]
  }
  return s
}
