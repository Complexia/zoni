// The f64 encoding: JavaScript number semantics, including NaN, infinities
// and -0, where an integer shortcut would prove false claims.
// expect readLength: proved
// expect readLengthSigned: refuted
// expect mid: not-proved
// expect clampByte: refuted
// expect clampByteFixed: proved
// expect doubled: proved
// expect negZeroProduct: not-proved
// expect negZeroRemainder: not-proved
// expect remainderRange: proved
// expect shiftedByte: proved

export function readLength(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0 && result <= 4294967295 && Math.floor(result) === result)"
  "ensures bytes.length >= 4 || result === undefined"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3]
}

// The signed bitwise mistake: ff ff ff ff gives -1.
export function readLengthSigned(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0)"
  if (bytes.length < 4) return undefined
  return (bytes[0] << 24) | (bytes[1] << 16) | (bytes[2] << 8) | bytes[3]
}

// Infinite inputs give NaN.
export function mid(lo: number, hi: number): number {
  "use native"
  "requires lo <= hi"
  "ensures lo <= result && result <= hi"
  return lo + (hi - lo) / 2
}

// NaN passes both guards.
export function clampByte(x: number): number {
  "use native"
  "ensures result >= 0 && result <= 255"
  if (x < 0) return 0
  if (x > 255) return 255
  return Math.trunc(x)
}

export function clampByteFixed(x: number): number {
  "use native"
  "ensures result >= 0 && result <= 255 && Math.trunc(result) === result"
  if (!(x >= 0)) return 0
  if (x > 255) return 255
  return Math.trunc(x)
}

export function doubled(buf: Uint8Array): number | undefined {
  "use native"
  "ensures result === undefined || result % 2 === 0"
  const n = buf[0]
  if (n === undefined) return undefined
  return n * 2
}

// 0 * -1 is -0, and 1 / -0 is -Infinity.
export function negZeroProduct(bytes: Uint8Array): number {
  "use native"
  "ensures result !== -Infinity"
  if (bytes.length === 0) return 0
  return 1 / (bytes[0] * -1)
}

// -3 % 3 is -0.
export function negZeroRemainder(bytes: Uint8Array): number {
  "use native"
  "ensures result !== -Infinity"
  if (bytes.length === 0) return 0
  return 1 / ((0 - bytes[0]) % 3)
}

export function remainderRange(bytes: Uint8Array): number {
  "use native"
  "ensures result >= 0 && result < 7"
  if (bytes.length === 0) return 0
  return bytes[0] % 7
}

export function shiftedByte(bytes: Uint8Array): number {
  "use native"
  "ensures result >= 0 && result <= 65280"
  if (bytes.length === 0) return 0
  return (bytes[0] << 8) & 0xff00
}
