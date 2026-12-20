// The four-byte reader with the contract examples/packet/packet.ts had before
// journal E22. It only bounds the result, so `zoni challenge` finds wrong
// implementations it accepts: returning 0 for every input of four or more
// bytes, reading the bytes in the wrong order, and so on. Kept as a
// regression fixture; do not strengthen it.

export function readLength(bytes: Uint8Array): number | undefined {
  "use native"
  "ensures bytes.length < 4 || (result !== undefined && result >= 0 && result <= 4294967295 && Math.floor(result) === result)"
  "ensures bytes.length >= 4 || result === undefined"
  if (bytes.length < 4) return undefined
  return bytes[0] * 16777216 + bytes[1] * 65536
       + bytes[2] * 256 + bytes[3]
}
