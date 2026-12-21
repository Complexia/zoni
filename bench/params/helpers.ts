// A strict RFC 8259 JSON validator over UTF-8 bytes.
//
// `validateJson(data)` is true exactly when `data` is one JSON text:
// optional whitespace, one value, optional whitespace, and nothing else.
// The grammar is RFC 8259's, with no extensions:
// - whitespace is space, tab, line feed and carriage return only;
// - numbers are `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`;
// - strings hold no raw byte below 0x20, and escapes are `\" \\ \/ \b \f \n
//   \r \t` or `\u` with four hex digits. A `\u` escape may name a lone
//   surrogate: the RFC's grammar allows it (section 8.2), and so does
//   `JSON.parse`;
// - a leading byte order mark is rejected (section 8.1 allows either).
// The text must be well-formed UTF-8 (RFC 3629): no overlong forms, no
// encoded surrogates (U+D800..U+DFFF), nothing above U+10FFFF, no stray or
// missing continuation bytes.
//
// Nesting is tracked without recursion, one bit per open container (1 for an
// object, 0 for an array): the innermost 32 levels in `top`, and older levels
// in the 32-bit words `s1`..`s7`, which shift by one word whenever `top`
// fills or empties. Texts nested deeper than MAX_DEPTH = 256 are rejected,
// as RFC 8259 section 9 permits. The subset has no arrays, so the stack is a
// fixed set of locals.

const MAX_DEPTH = 256

// Index of the first byte at or after `start` that is not JSON whitespace.
function skipWs(data: Uint8Array, start: number): number {
  "use native"
  const n = data.length
  let i = start
  while (i < n) {
    const c = data[i]!
    if (c !== 32 && c !== 10 && c !== 13 && c !== 9) return i
    i++
  }
  return i
}

// Element reads are `number | undefined` at run time (undefined past the
// end), so the byte classes take either. (Zoni narrows `const`s, not
// parameters, hence the copy.)
function isHex(c: number | undefined): boolean {
  "use native"
  const v = c
  if (v === undefined) return false
  return (v >= 48 && v <= 57) || (v >= 97 && v <= 102) || (v >= 65 && v <= 70)
}

function isDigit(c: number | undefined): boolean {
  "use native"
  const v = c
  return v !== undefined && v >= 48 && v <= 57
}

// The length of the well-formed UTF-8 sequence of two to four bytes that
// starts at `i` (where data[i] >= 0x80), or 0 if there is none (RFC 3629,
// section 4).
function utf8Length(data: Uint8Array, i: number): number {
  "use native"
  const n = data.length
  const c = data[i]!
  if (c < 0xc2) return 0 // a continuation byte, or C0/C1 (always overlong)
  if (c < 0xe0) {
    if (i + 1 >= n) return 0
    const c1 = data[i + 1]!
    return c1 >= 0x80 && c1 <= 0xbf ? 2 : 0
  }
  if (c < 0xf0) {
    if (i + 2 >= n) return 0
    const c1 = data[i + 1]!
    const c2 = data[i + 2]!
    // E0 needs A0..BF (no overlongs), ED needs 80..9F (no surrogates).
    const lo = c === 0xe0 ? 0xa0 : 0x80
    const hi = c === 0xed ? 0x9f : 0xbf
    if (c1 < lo || c1 > hi) return 0
    return c2 >= 0x80 && c2 <= 0xbf ? 3 : 0
  }
  if (c < 0xf5) {
    if (i + 3 >= n) return 0
    const c1 = data[i + 1]!
    const c2 = data[i + 2]!
    const c3 = data[i + 3]!
    // F0 needs 90..BF (no overlongs), F4 needs 80..8F (nothing past U+10FFFF).
    const lo = c === 0xf0 ? 0x90 : 0x80
    const hi = c === 0xf4 ? 0x8f : 0xbf
    if (c1 < lo || c1 > hi) return 0
    if (c2 < 0x80 || c2 > 0xbf) return 0
    return c3 >= 0x80 && c3 <= 0xbf ? 4 : 0
  }
  return 0 // F5..FF never appear in UTF-8
}

// `start` is just after an opening quote. Returns the index just after the
// closing quote, or -1 if the string is malformed or unterminated.
function scanString(data: Uint8Array, start: number): number {
  "use native"
  const n = data.length
  let i = start
  while (i < n) {
    const c = data[i]!
    if (c === 34) return i + 1
    if (c === 92) {
      if (i + 1 >= n) return -1
      const e = data[i + 1]!
      if (e === 117) {
        if (i + 5 >= n) return -1
        if (!isHex(data[i + 2]!) || !isHex(data[i + 3]!) || !isHex(data[i + 4]!) || !isHex(data[i + 5]!)) return -1
        i += 6
      } else if (e === 34 || e === 92 || e === 47 || e === 98 || e === 102 || e === 110 || e === 114 || e === 116) {
        i += 2
      } else {
        return -1
      }
    } else if (c < 32) {
      return -1
    } else if (c < 128) {
      i++
    } else {
      const w = utf8Length(data, i)
      if (w === 0) return -1
      i += w
    }
  }
  return -1
}

// A number starting at `start`. Returns the index just after it, or -1.
function scanNumber(data: Uint8Array, start: number): number {
  "use native"
  const n = data.length
  let i = start
  if (i < n && data[i]! === 45) i++
  if (i >= n) return -1
  const c = data[i]!
  if (c === 48) {
    i++
  } else if (c >= 49 && c <= 57) {
    i++
    while (i < n && isDigit(data[i]!)) i++
  } else {
    return -1
  }
  if (i < n && data[i]! === 46) {
    i++
    if (!(i < n && isDigit(data[i]!))) return -1
    while (i < n && isDigit(data[i]!)) i++
  }
  if (i < n && (data[i]! === 101 || data[i]! === 69)) {
    i++
    if (i < n && (data[i]! === 43 || data[i]! === 45)) i++
    if (!(i < n && isDigit(data[i]!))) return -1
    while (i < n && isDigit(data[i]!)) i++
  }
  return i
}

// An object member's key and colon, from `start` (whitespace already
// skipped). Returns the index of the member's value (whitespace skipped), or
// -1.
function scanKey(data: Uint8Array, start: number): number {
  "use native"
  const n = data.length
  if (start >= n || data[start]! !== 34) return -1
  let i = scanString(data, start + 1)
  if (i < 0) return -1
  i = skipWs(data, i)
  if (i >= n || data[i]! !== 58) return -1
  return skipWs(data, i + 1)
}

// Validates `data` and returns -1 if it is not one JSON text. Otherwise it
// returns 1 (`what` = 0), the maximum nesting depth (`what` = 1, 0 for a
// scalar), or the number of values, keys excluded (`what` = 2).
function scan(data: Uint8Array, what: number): number {
  "use native"
  const n = data.length
  let i = skipWs(data, 0)
  let depth = 0
  let deepest = 0
  let values = 0
  let top = 0
  let s1 = 0
  let s2 = 0
  let s3 = 0
  let s4 = 0
  let s5 = 0
  let s6 = 0
  let s7 = 0
  while (true) {
    // A value starts at `i`.
    if (i >= n) return -1
    const c = data[i]!
    values++
    if (c === 123 || c === 91) {
      if (depth === MAX_DEPTH) return -1
      if (depth > 0 && (depth & 31) === 0) {
        s7 = s6
        s6 = s5
        s5 = s4
        s4 = s3
        s3 = s2
        s2 = s1
        s1 = top
        top = 0
      }
      top = (top << 1) | (c === 123 ? 1 : 0)
      depth++
      if (depth > deepest) deepest = depth
      i = skipWs(data, i + 1)
      // `}` is `{` + 2 and `]` is `[` + 2. An empty container goes straight
      // to the closing code below.
      if (!(i < n && data[i]! === c + 2)) {
        if (c === 123) {
          i = scanKey(data, i)
          if (i < 0) return -1
        }
        continue
      }
    } else if (c === 34) {
      i = scanString(data, i + 1)
      if (i < 0) return -1
      i = skipWs(data, i)
    } else if (c === 45 || (c >= 48 && c <= 57)) {
      i = scanNumber(data, i)
      if (i < 0) return -1
      i = skipWs(data, i)
    } else if (c === 116) {
      if (!(i + 3 < n && data[i + 1]! === 114 && data[i + 2]! === 117 && data[i + 3]! === 101)) return -1
      i = skipWs(data, i + 4)
    } else if (c === 102) {
      if (!(i + 4 < n && data[i + 1]! === 97 && data[i + 2]! === 108 && data[i + 3]! === 115 && data[i + 4]! === 101)) return -1
      i = skipWs(data, i + 5)
    } else if (c === 110) {
      if (!(i + 3 < n && data[i + 1]! === 117 && data[i + 2]! === 108 && data[i + 3]! === 108)) return -1
      i = skipWs(data, i + 4)
    } else {
      return -1
    }
    // After a value (or at the closer of an empty container): `,` or the
    // closer of the innermost container, or the end of the text.
    while (true) {
      if (depth === 0) {
        if (i !== n) return -1
        if (what === 1) return deepest
        if (what === 2) return values
        return 1
      }
      if (i >= n) return -1
      const d = data[i]!
      const inObject = (top & 1) === 1
      if (d === 44) {
        i = skipWs(data, i + 1)
        if (inObject) {
          i = scanKey(data, i)
          if (i < 0) return -1
        }
        break
      }
      if (d !== (inObject ? 125 : 93)) return -1
      depth--
      top = top >> 1
      if (depth > 0 && (depth & 31) === 0) {
        top = s1
        s1 = s2
        s2 = s3
        s3 = s4
        s4 = s5
        s5 = s6
        s6 = s7
        s7 = 0
      }
      i = skipWs(data, i + 1)
    }
  }
}

export function validateJson(data: Uint8Array): boolean {
  "use native"
  return scan(data, 0) >= 0
}

// The deepest nesting of arrays and objects (0 for a scalar), or -1 if
// `data` is not valid JSON.
export function jsonDepth(data: Uint8Array): number {
  "use native"
  return scan(data, 1)
}

// The number of values (scalars, arrays and objects, but not keys), or -1 if
// `data` is not valid JSON.
export function jsonValues(data: Uint8Array): number {
  "use native"
  return scan(data, 2)
}

// The benchmark entry: validate `data` and `data` without its last byte
// (never valid for the benchmark's input, which ends in `}`), alternately.
// @numbers bench 0 1 2 3
export function bench(data: Uint8Array, iterations: number): number {
  "use native"
  let valid = 0
  for (let k = 0; k < iterations; k++) {
    if (validateJson(data.subarray(0, data.length - (k % 2)))) valid++
  }
  return valid
}
