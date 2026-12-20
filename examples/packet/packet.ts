// The four-byte big-endian length reader from the Zoni proposal (section 5).
// `readLength` opts into native compilation. Everything else in this file is
// ordinary TypeScript.

export function readLength(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0 && result <= 4294967295 && Math.floor(result) === result)"
  "ensures bytes.length >= 4 || result === undefined"
  "ensures bytes.length < 4 || (result !== undefined && result === bytes[0] * 16777216 + bytes[1] * 65536 + bytes[2] * 256 + bytes[3])"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536
       + bytes[2] * 256 + bytes[3]
}

// A deliberately wrong variant: the signed bitwise conversion that the first
// experiment must catch. `ff ff ff ff` gives -1 instead of 4294967295.
export function readLengthSigned(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0)"
  if (bytes.length < 4) return undefined
  return (bytes[0] << 24) | (bytes[1] << 16) | (bytes[2] << 8) | bytes[3]
}

// Not native: left to the JavaScript toolchain.
export function describe(bytes: Uint8Array): string {
  const n = readLength(bytes)
  return n === undefined ? "short input" : `length ${n}`
}
