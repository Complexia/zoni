// Writes to byte arrays (journal E35): two arrays may be the same memory or
// overlap, loops and calls may change what they write, `ensures` read the
// memory as it is at return, and a write is modulo 256.

// Two parameters may be the same memory.
// expect alias: refuted
export function alias(a: Uint8Array, b: Uint8Array): number {
  "use native"
  "requires a.length === 1 && b.length === 1"
  "ensures result === 1"
  a[0] = 1
  b[0] = 2
  return a[0] ?? -1
}
// expect aliasEither: proved
export function aliasEither(a: Uint8Array, b: Uint8Array): number {
  "use native"
  "requires a.length === 1 && b.length === 1"
  "ensures result === 1 || result === 2"
  a[0] = 1
  b[0] = 2
  return a[0] ?? -1
}
// They may overlap by some bytes only.
// expect partial: refuted
export function partial(a: Uint8Array, b: Uint8Array): number {
  "use native"
  "requires a.length === 4 && b.length === 4"
  "ensures result === 1 || b[3] === 1"
  a[3] = 1
  b[0] = 2
  return a[3] ?? -1
}
// expect sameArray: proved
export function sameArray(a: Uint8Array, b: Uint8Array): number {
  "use native"
  "requires a.length === 256 && b.length === 2"
  "ensures result === 1"
  const i = b[0] ?? 0
  const j = b[1] ?? 0
  if (i === j) return 1
  a[i] = 1
  a[j] = 2
  return a[i] ?? -1
}
// expect sameIndex: refuted
export function sameIndex(a: Uint8Array, b: Uint8Array): number {
  "use native"
  "requires a.length === 256 && b.length === 2"
  "ensures result === 1"
  const i = b[0] ?? 0
  const j = b[1] ?? 0
  a[i] = 1
  a[j] = 2
  return a[i] ?? -1
}
// A view is the same memory, at its own offset.
// expect view: proved
export function view(a: Uint8Array): number {
  "use native"
  "requires a.length === 8"
  "ensures result === 5 && a[3] === 5"
  a.subarray(1)[2] = 5
  return a[3] ?? -1
}
// expect viewWrong: refuted
export function viewWrong(a: Uint8Array): number {
  "use native"
  "requires a.length === 8"
  "ensures a[2] === 5"
  a[2] = 0
  a.subarray(1)[2] = 5
  return 0
}
// A copy is not.
// expect copied: proved
export function copied(a: Uint8Array): number {
  "use native"
  "requires a.length === 4"
  "ensures result === 1 && a[0] === 2"
  a[0] = 1
  const c = a.slice()
  a[0] = 2
  return c[0] ?? -1
}
// expect copiedWrong: refuted
export function copiedWrong(a: Uint8Array): number {
  "use native"
  "requires a.length === 4"
  "ensures result === 2"
  a[0] = 1
  const c = a.slice()
  a[0] = 2
  return c[0] ?? -1
}
// Writing to a copy leaves the original, and two copies are apart.
// expect copyWritten: proved
export function copyWritten(a: Uint8Array): number {
  "use native"
  "requires a.length === 4"
  "ensures result === 1 && a[0] === 1"
  a[0] = 1
  const c = a.slice()
  const d = c.slice()
  c[0] = 2
  d[0] = 3
  if (c[0] !== 2 || d[0] !== 3) return 9
  return a[0] ?? -1
}
// expect copyOfCopy: proved
export function copyOfCopy(a: Uint8Array): number {
  "use native"
  "requires a.length === 4"
  "ensures result === 6"
  a[2] = 6
  const c = a.slice(1).slice(1)
  a[2] = 7
  return c[0] ?? -1
}
// The byte that is not in the copy is the one after it.
// expect copyRange: refuted
export function copyRange(a: Uint8Array): number {
  "use native"
  "requires a.length === 4"
  "ensures result === 6"
  a[2] = 6
  const c = a.slice(0, 2)
  return c[2] ?? 0
}
// A copy from an earlier turn of the loop may be the one written to.
// expect copyLoop: not-proved
export function copyLoop(a: Uint8Array): number {
  "use native"
  "requires a.length === 1"
  "ensures result === 0"
  a[0] = 0
  let c = a.slice()
  for (let i = 0; i < 3; i++) {
    const d = c
    c = a.slice()
    d[0] = 1
    c[0] = 1
  }
  return c[0] ?? -1
}
// A loop that writes forgets the memory.
// expect loop: not-proved
export function loop(a: Uint8Array): number {
  "use native"
  "requires a.length >= 1 && a.length <= 100"
  "ensures result === 1"
  a[0] = 1
  for (let i = 0; i < a.length; i++) a[i] = 0
  return a[0] ?? -1
}
// Also one that writes only through a call, or another array.
function clear(b: Uint8Array): void {
  "use native"
  b[0] = 0
}
// expect loopCall: not-proved
export function loopCall(a: Uint8Array, b: Uint8Array): number {
  "use native"
  "requires a.length >= 1 && a.length <= 100"
  "ensures result === 1"
  a[0] = 1
  for (let i = 0; i < 3; i++) clear(b)
  return a[0] ?? -1
}
// expect loopInvariant: proved
export function loopInvariant(a: Uint8Array): number {
  "use native"
  "requires a.length >= 1 && a.length <= 100"
  "ensures result === 0"
  a[0] = 0
  for (let i = 1; i < a.length; i++) {
    "invariant a[0] === 0"
    "invariant i >= 1"
    a[i] = i
  }
  return a[0] ?? -1
}
// A loop that writes nothing forgets nothing.
// expect loopRead: proved
export function loopRead(a: Uint8Array): number {
  "use native"
  "requires a.length >= 1 && a.length <= 100"
  "ensures result === 1"
  a[0] = 1
  let n = 0
  for (let i = 0; i < a.length; i++) n = i
  return a[0] ?? -1
}
// A call taken by its contract may write anywhere in memory; only the
// contract says what is there after it.
function setFirst(b: Uint8Array, v: number): void {
  "use native"
  "requires b.length >= 1 && v >= 0 && v <= 255 && Math.floor(v) === v"
  "ensures b[0] === v"
  b[0] = v
  for (let i = 1; i < b.length; i++) {
    "invariant i >= 1"
    "invariant b[0] === v"
    b[i] = 0
  }
}
// expect callContract: proved
export function callContract(a: Uint8Array): number {
  "use native"
  "requires a.length >= 2"
  "ensures result === 7"
  setFirst(a, 7)
  return a[0] ?? -1
}
// expect callForgets: not-proved
export function callForgets(a: Uint8Array): number {
  "use native"
  "requires a.length >= 2"
  "ensures result === 9"
  a[1] = 9
  setFirst(a, 7)
  return a[1] ?? -1
}
// ToUint8, and what is out of range is not stored.
// expect wraps: proved
export function wraps(a: Uint8Array): number {
  "use native"
  "requires a.length === 2"
  "ensures result === 0 && a[1] === 255"
  a[0] = 256
  a[1] = -1
  a[2] = 9
  a[-1] = 9
  a[0.5] = 9
  return a[0] ?? -1
}
// expect wrapsWrong: refuted
export function wrapsWrong(a: Uint8Array): number {
  "use native"
  "requires a.length === 2"
  "ensures result === 256"
  a[0] = 256
  return a[0] ?? -1
}
// A stored value that does not fit gives no false fact about the bytes.
// expect noFalseFact: refuted
export function noFalseFact(a: Uint8Array, v: number): number {
  "use native"
  "requires a.length === 1 && v >= 0 && v <= 1000 && Math.floor(v) === v"
  "ensures v <= 255"
  a[0] = v
  return a[0] ?? -1
}
// Statements after the write see it; `requires` spoke of the memory before.
// expect afterWrite: refuted
export function afterWrite(a: Uint8Array): number {
  "use native"
  "requires a.length === 1 && a[0] === 3"
  "ensures a[0] === 3"
  a[0]++
  return 0
}
// A loop's measure reads the memory as it is then.
// expect countdown: proved
export function countdown(a: Uint8Array): number {
  "use native"
  "requires a.length === 1"
  "ensures a[0] === 0"
  while (a[0]! > 0) {
    "decreases a[0] ?? 0"
    a[0]--
  }
  return 0
}
// expect noCountdown: not-proved
export function noCountdown(a: Uint8Array): number {
  "use native"
  "requires a.length === 1"
  while (a[0]! > 0) {
    "decreases a[0] ?? 0"
    a[0]++
  }
  return 0
}
// A recursion's measure is compared with its value at entry, not with what
// the body has since written.
// expect recurse: proved
export function recurse(a: Uint8Array): number {
  "use native"
  "requires a.length === 1"
  "decreases a[0] ?? 0"
  if (a[0]! === 0) return 0
  a[0]--
  return recurse(a)
}
// expect recurseWrong: refuted
export function recurseWrong(a: Uint8Array): number {
  "use native"
  "requires a.length === 1"
  "decreases a[0] ?? 0"
  if (a[0]! === 0) return 0
  a[0] = 200
  return recurseWrong(a)
}
// The index of a compound assignment is evaluated once. Evaluated twice,
// `twice` was proved.
function next(a: Uint8Array): number {
  "use native"
  a[0]++
  return a[0] ?? 0
}
// expect once: proved
export function once(a: Uint8Array): number {
  "use native"
  "requires a.length === 4 && a[0] === 0 && a[1] === 0 && a[2] === 0"
  "ensures a[0] === 1 && a[1] === 1 && a[2] === 0"
  a[next(a)] += 1
  return a[0] ?? 0
}
// expect twice: refuted
export function twice(a: Uint8Array): number {
  "use native"
  "requires a.length === 4 && a[0] === 0 && a[1] === 0 && a[2] === 0"
  "ensures a[0] === 2 && a[2] === 1"
  a[next(a)] += 1
  return a[0] ?? 0
}
// `===` evaluates its left side first. With the operands swapped, as they
// were for a call compared with an element, `readFirst` was proved.
// expect callFirst: proved
export function callFirst(a: Uint8Array): boolean {
  "use native"
  "requires a.length === 1 && a[0] === 0"
  "ensures result"
  return next(a) === a[0]
}
// expect readFirst: refuted
export function readFirst(a: Uint8Array): boolean {
  "use native"
  "requires a.length === 1 && a[0] === 0"
  "ensures !result"
  return next(a) === a[0]
}
