// TypeScript contracts carried to Rattle (journal E19). Number lowering
// retypes `readLength`'s result to an integer, and each clause with an exact
// integer restatement goes to Rattle. Clauses whose `f64` meaning could
// differ from the integer one are left out.

// True: proved about the compiled code.
export function readLength(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0 && result <= 4294967295 && Math.floor(result) === result)"
  "ensures bytes.length >= 4 || result === undefined"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3]
}

// False (the bound is off by one): never proved.
export function readLengthOffByOne(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result <= 4294967294)"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3]
}

// True over the integers, false for doubles: `r * 2^32 + 1` rounds once
// `r * 2^32` passes 2^53. Not restated, so not stated to Rattle.
export function readLengthRounding(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || result === undefined || result * 4294967296 + 1 !== result * 4294967296"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3]
}

// Fifth review (journal E21). False for `x = NaN`: the reassigned parameter
// is not an integer on entry, so the clause is not restated.
export function clampTo(x: number): number {
  "use native"
  "ensures x === x"
  if (x > 255) x = 255
  return x
}

// `scaled` is only called with integers, so lowering specializes its
// parameter, but its contract is about every double: false for 0.5, and not
// restated.
function scaled(x: number): number {
  "use native"
  "ensures result === Math.floor(x)"
  return x
}

export function useScaled(n: number): number {
  "use native"
  return scaled(3) + n
}

// A `requires` over a specialized parameter is restated over the range the
// callers pass (journal E31), so the contract reaches Rattle, which proves
// it for the module's own calls (the lowered `requires` include that range).
// Before, the `requires` had no restatement and the contract was left out.
function byteClass(data: Uint8Array, i: number): number {
  "use native"
  "requires i >= 0 && i < data.length"
  "ensures result === 1 || result === 2"
  return data[i]! < 128 ? 1 : 2
}

export function byteClasses(data: Uint8Array): number {
  "use native"
  let s = 0
  for (let i = 0; i < data.length; i++) s += byteClass(data, i)
  return s
}
