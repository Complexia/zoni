// Task 1, repaired: case-insensitive header names without copying.
// Zero-allocation HTTP/1.1 header scanning over a borrowed byte buffer.
//
// Every native function here promises `allocations 0` and `effects {}`:
// it reads the caller's bytes in place and never copies them. The
// non-native `contentLength` at the bottom is ordinary TypeScript glue.

/** Index just past the next CRLF at or after `from`, or -1. */
function nextLine(buf: Uint8Array, from: number): number {
  "use native"
  "allocations 0"
  "effects {}"
  for (let i = from; i + 1 < buf.length; i++) {
    if (buf[i] === 13 && buf[i + 1] === 10) return i + 2
  }
  return -1
}

/** ASCII lowercase of one byte. */
function lower(b: number): number {
  "use native"
  "ensures !(b >= 65 && b <= 90) || result === b + 32"
  "ensures (b >= 65 && b <= 90) || result === b || (b !== b && result !== result)"
  "allocations 0"
  "effects {}"
  return b >= 65 && b <= 90 ? b + 32 : b
}

/** Does the line at `at` start with `name` followed by `:`? Case-insensitive,
 *  comparing in place. */
function fieldMatches(buf: Uint8Array, at: number, name: Uint8Array): boolean {
  "use native"
  "ensures !result || (at + name.length < buf.length && buf[at + name.length] === 58)"
  "allocations 0"
  "effects {}"
  if (at + name.length >= buf.length) return false
  for (let k = 0; k < name.length; k++) {
    if (lower(buf[at + k] ?? 0) !== lower(name[k] ?? 0)) return false
  }
  return buf[at + name.length] === 58
}

/** Index of the first byte of header `name`'s value, or -1. */
export function valueStart(buf: Uint8Array, name: Uint8Array): number {
  "use native"
  "allocations 0"
  "effects {}"
  let line = nextLine(buf, 0)
  while (line >= 0 && line < buf.length) {
    if (buf[line] === 13) return -1
    if (fieldMatches(buf, line, name)) {
      let v = line + name.length + 1
      while (v < buf.length && (buf[v] === 32 || buf[v] === 9)) v++
      return v
    }
    line = nextLine(buf, line)
  }
  return -1
}

// @numbers valueEnd 0 1 5 16 17 30 1000 -1 0.5 NaN
/** Index of the CR that ends the value starting at `start`. */
export function valueEnd(buf: Uint8Array, start: number): number {
  "use native"
  "allocations 0"
  "effects {}"
  let i = start
  while (i < buf.length && buf[i] !== 13) i++
  return i
}

// @numbers parseUint 0 1 2 3 5 16 17 20 33 60 -1 0.5 NaN
/** Decimal digits in [from, to) as a number, or undefined if malformed or
 *  larger than 2^53 - 1. */
export function parseUint(buf: Uint8Array, from: number, to: number): number | undefined {
  "use native"
  "ensures !(from >= to) || result === undefined"
  "allocations 0"
  "effects {}"
  if (from >= to) return undefined
  let n = 0
  for (let i = from; i < to; i++) {
    const d = (buf[i] ?? 0) - 48
    if (d < 0 || d > 9) return undefined
    if (n > (Number.MAX_SAFE_INTEGER - d) / 10) return undefined
    n = n * 10 + d
  }
  return n
}

/** The Content-Length of a request head, using `name` as the header name. */
export function contentLengthOf(buf: Uint8Array, name: Uint8Array): number | undefined {
  "use native"
  "allocations 0"
  "effects {}"
  const s = valueStart(buf, name)
  if (s < 0) return undefined
  return parseUint(buf, s, valueEnd(buf, s))
}

// Ordinary TypeScript: not compiled natively.
export function contentLength(head: Uint8Array): number | undefined {
  return contentLengthOf(head, new TextEncoder().encode("Content-Length"))
}

// @case valueStart hex:474554202f20485454502f312e310d0a486f73743a206578616d706c652e636f6d0d0a436f6e74656e742d4c656e6774683a2034320d0a4163636570743a202a2f2a0d0a0d0a626f6479 hex:436f6e74656e742d4c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a486f73743a206578616d706c652e636f6d0d0a436f6e74656e742d4c656e6774683a2034320d0a4163636570743a202a2f2a0d0a0d0a626f6479 hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a486f73743a206578616d706c652e636f6d0d0a436f6e74656e742d4c656e6774683a2034320d0a4163636570743a202a2f2a0d0a0d0a626f6479 hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a486f73743a206578616d706c652e636f6d0d0a436f6e74656e742d4c656e6774683a2034320d0a4163636570743a202a2f2a0d0a0d0a626f6479 hex:636f6e74656e742d6c656e677468
// @case valueStart hex:504f5354202f7820485454502f312e310d0a636f6e74656e742d6c656e6774683a370d0a0d0a hex:436f6e74656e742d4c656e677468
// @case valueStart hex:504f5354202f7820485454502f312e310d0a636f6e74656e742d6c656e6774683a370d0a0d0a hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:504f5354202f7820485454502f312e310d0a636f6e74656e742d6c656e6774683a370d0a0d0a hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:504f5354202f7820485454502f312e310d0a636f6e74656e742d6c656e6774683a370d0a0d0a hex:636f6e74656e742d6c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a486f73743a20610d0a0d0a hex:436f6e74656e742d4c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a486f73743a20610d0a0d0a hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a486f73743a20610d0a0d0a hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a486f73743a20610d0a0d0a hex:636f6e74656e742d6c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2039393939393939393939393939393939393939390d0a0d0a hex:436f6e74656e742d4c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2039393939393939393939393939393939393939390d0a0d0a hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2039393939393939393939393939393939393939390d0a0d0a hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2039393939393939393939393939393939393939390d0a0d0a hex:636f6e74656e742d6c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2031780d0a0d0a hex:436f6e74656e742d4c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2031780d0a0d0a hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2031780d0a0d0a hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e6774683a2031780d0a0d0a hex:636f6e74656e742d6c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e677468793a20350d0a436f6e74656e742d4c656e6774683a20202031320d0a0d0a hex:436f6e74656e742d4c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e677468793a20350d0a436f6e74656e742d4c656e6774683a20202031320d0a0d0a hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e677468793a20350d0a436f6e74656e742d4c656e6774683a20202031320d0a0d0a hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e677468793a20350d0a436f6e74656e742d4c656e6774683a20202031320d0a0d0a hex:636f6e74656e742d6c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e hex:436f6e74656e742d4c656e677468
// @case valueStart hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex:474554202f20485454502f312e310d0a436f6e74656e742d4c656e hex:636f6e74656e742d6c656e677468
// @case valueStart hex: hex:436f6e74656e742d4c656e677468
// @case valueStart hex: hex:636f6e74656e742d6c656e677468
// @case contentLengthOf hex: hex:436f6e74656e742d4c656e677468
// @case contentLengthOf hex: hex:636f6e74656e742d6c656e677468
