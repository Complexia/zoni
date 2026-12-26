// A Rattle-proved contract of a specialized function assumes the parameter
// ranges number lowering stated (journal E31). Rattle proves
// `ranges → clause` and does not check callers, so a strict build counts the
// contract as established only where Z3 proves every call in the lowered
// module meets the ranges.

function skip(data: Uint8Array, start: number): number {
  "use native"
  let i = start
  while (i < data.length && data[i]! === 32) i++
  return i
}

// True for every double. Its index comes from `skip`'s results, whose lower
// bound (0) Z3 sees through `skip`'s loop exit, since the caller's code
// after an inlined call is checked under the callee's return condition
// (journal E34): the compiled-code contract is established. (Before E34
// only the lowering's analysis knew the bound, and it was not.)
function classAfterSpaces(data: Uint8Array, i: number): number {
  "use native"
  "ensures result === 1 || result === 2"
  return data[i]! < 128 ? 1 : 2
}

export function anyHighWord(data: Uint8Array): number {
  "use native"
  let i = skip(data, 0)
  let found = 0
  while (i < data.length) {
    if (classAfterSpaces(data, i) === 2) found = 1
    i = skip(data, i + 1)
  }
  return found
}

// The same contract, called from a loop whose invariant gives Z3 the range:
// established.
function classAt(data: Uint8Array, i: number): number {
  "use native"
  "ensures result === 1 || result === 2"
  return data[i]! < 128 ? 1 : 2
}

export function firstHigh(data: Uint8Array): number {
  "use native"
  for (let i = 0; i < data.length; i++) {
    if (classAt(data, i) === 2) return i
  }
  return -1
}


// The same with a `skip` that has a contract. Calls to it are modular, so
// Z3 knows only its `ensures` (which says nothing), while the lowering's
// analysis still knows its results are at least 0: the compiled-code
// contract is not established.
function skipStated(data: Uint8Array, start: number): number {
  "use native"
  "ensures result === result || result !== result"
  let i = start
  while (i < data.length && data[i]! === 32) i++
  return i
}

function classAfterStated(data: Uint8Array, i: number): number {
  "use native"
  "ensures result === 1 || result === 2"
  return data[i]! < 128 ? 1 : 2
}

export function anyHighStated(data: Uint8Array): number {
  "use native"
  let i = skipStated(data, 0)
  let found = 0
  while (i < data.length) {
    if (classAfterStated(data, i) === 2) found = 1
    i = skipStated(data, i + 1)
  }
  return found
}
