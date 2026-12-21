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
// One loop reads the text token by token, without recursion. Nesting is a
// stack of bits, one per open container (1 for an object, 0 for an array):
// the innermost 32 levels in `top`, and older levels in the 32-bit words
// `s1`..`s7`, which shift by one word whenever `top` fills or empties. The
// native subset has no arrays, so the stack is a fixed set of locals, and
// texts nested deeper than MAX_DEPTH = 256 are rejected, as RFC 8259 section
// 9 permits.
//
// Everything that tracks a position is in one function, `scan`: number
// lowering then proves every read in bounds, and Z3 proves the lowered code
// free of traps (examples/json/README.md says why, and what that rests on).

const MAX_DEPTH = 256

// What the next token may be.
const VALUE = 0 // a value: at the start, after `:`, after `,` in an array
const FIRST_VALUE = 1 // a value or `]`: just after `[`
const FIRST_KEY = 2 // a key or `}`: just after `{`
const KEY = 3 // a key: after `,` in an object
const COLON = 4 // `:`: after a key
const AFTER = 5 // `,` or a closer, or the end at depth 0: after a value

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

// Is `c` a UTF-8 continuation byte (80..BF)?
function isCont(c: number | undefined): boolean {
  "use native"
  const v = c
  return v !== undefined && v >= 0x80 && v <= 0xbf
}

// Returns -1 if `data` is not one JSON text, and otherwise the deepest
// nesting of arrays and objects in it (0 for a scalar).
//
// One loop reads a token per iteration. `state` says which tokens may come
// next, and `depth` and the bit stack say which container is open.
function scan(data: Uint8Array): number {
  "use native"
  const n = data.length
  let i = 0
  let state = VALUE
  let depth = 0
  let deepest = 0
  // Container kinds, one bit per open container (1 = object), innermost in
  // bit 0: the innermost 32 levels in `top`, the next 32 in `s1`, and so on.
  let top = 0
  let s1 = 0
  let s2 = 0
  let s3 = 0
  let s4 = 0
  let s5 = 0
  let s6 = 0
  let s7 = 0
  while (true) {
    "invariant i >= 0 && i <= n"
    "invariant depth >= 0 && depth <= deepest && deepest <= MAX_DEPTH && Math.floor(deepest) === deepest"
    while (i < n) {
      "invariant i >= 0 && i <= n"
      const w = data[i]!
      if (w !== 32 && w !== 10 && w !== 13 && w !== 9) break
      i++
    }
    if (i >= n) {
      if (state !== AFTER || depth !== 0) return -1
      return deepest
    }
    const c = data[i]!
    if (c === 93 || c === 125) {
      // `]` or `}` closes the innermost container, after a value or just
      // after its opener.
      const inObject = (top & 1) === 1
      if (depth === 0 || c !== (inObject ? 125 : 93)) return -1
      if (state !== AFTER && state !== (inObject ? FIRST_KEY : FIRST_VALUE)) return -1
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
      i++
      state = AFTER
      continue
    }
    if (state === AFTER) {
      if (c !== 44 || depth === 0) return -1
      state = (top & 1) === 1 ? KEY : VALUE
      i++
      continue
    }
    if (state === COLON) {
      if (c !== 58) return -1
      state = VALUE
      i++
      continue
    }
    if (c === 34) {
      // A string: a key where one is due, a value otherwise.
      const isKey = state === KEY || state === FIRST_KEY
      i++
      while (i < n) {
        "invariant i >= 0 && i <= n"
        const b = data[i]!
        if (b === 34) break
        if (b === 92) {
          if (i >= n - 1) return -1
          const e = data[i + 1]!
          if (e === 117) {
            if (i >= n - 5) return -1
            if (!isHex(data[i + 2]!) || !isHex(data[i + 3]!) || !isHex(data[i + 4]!) || !isHex(data[i + 5]!)) return -1
            i += 6
          } else if (e === 34 || e === 92 || e === 47 || e === 98 || e === 102 || e === 110 || e === 114 || e === 116) {
            i += 2
          } else {
            return -1
          }
        } else if (b < 32) {
          return -1
        } else if (b < 128) {
          i++
        } else if (b < 0xc2) {
          return -1 // a continuation byte, or C0/C1 (always overlong)
        } else if (b < 0xe0) {
          if (i >= n - 1 || !isCont(data[i + 1]!)) return -1
          i += 2
        } else if (b < 0xf0) {
          // E0 needs A0..BF next (no overlongs), ED needs 80..9F (no surrogates).
          if (i >= n - 2) return -1
          const b1 = data[i + 1]!
          if (b1 < (b === 0xe0 ? 0xa0 : 0x80) || b1 > (b === 0xed ? 0x9f : 0xbf)) return -1
          if (!isCont(data[i + 2]!)) return -1
          i += 3
        } else if (b < 0xf5) {
          // F0 needs 90..BF next (no overlongs), F4 needs 80..8F (nothing past U+10FFFF).
          if (i >= n - 3) return -1
          const b1 = data[i + 1]!
          if (b1 < (b === 0xf0 ? 0x90 : 0x80) || b1 > (b === 0xf4 ? 0x8f : 0xbf)) return -1
          if (!isCont(data[i + 2]!) || !isCont(data[i + 3]!)) return -1
          i += 4
        } else {
          return -1 // F5..FF never appear in UTF-8
        }
      }
      if (i >= n) return -1 // no closing quote
      i++
      state = isKey ? COLON : AFTER
      continue
    }
    if (state === KEY || state === FIRST_KEY) return -1
    // A value other than a string.
    if (c === 123 || c === 91) {
      if (depth >= MAX_DEPTH) return -1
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
      i++
      state = c === 123 ? FIRST_KEY : FIRST_VALUE
      continue
    }
    if (c === 116) {
      if (!(i < n - 3 && data[i + 1]! === 114 && data[i + 2]! === 117 && data[i + 3]! === 101)) return -1
      i += 4
    } else if (c === 102) {
      if (!(i < n - 4 && data[i + 1]! === 97 && data[i + 2]! === 108 && data[i + 3]! === 115 && data[i + 4]! === 101)) return -1
      i += 5
    } else if (c === 110) {
      if (!(i < n - 3 && data[i + 1]! === 117 && data[i + 2]! === 108 && data[i + 3]! === 108)) return -1
      i += 4
    } else if (c === 45 || (c >= 48 && c <= 57)) {
      // -? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?
      if (c === 45) i++
      if (i >= n) return -1
      const d = data[i]!
      if (d === 48) {
        i++
      } else if (d >= 49 && d <= 57) {
        i++
        while (i < n && isDigit(data[i]!)) {
          "invariant i >= 0 && i <= n"
          i++
        }
      } else {
        return -1
      }
      if (i < n && data[i]! === 46) {
        i++
        if (!(i < n && isDigit(data[i]!))) return -1
        while (i < n && isDigit(data[i]!)) {
          "invariant i >= 0 && i <= n"
          i++
        }
      }
      if (i < n && (data[i]! === 101 || data[i]! === 69)) {
        i++
        if (i < n && (data[i]! === 43 || data[i]! === 45)) i++
        if (!(i < n && isDigit(data[i]!))) return -1
        while (i < n && isDigit(data[i]!)) {
          "invariant i >= 0 && i <= n"
          i++
        }
      }
    } else {
      return -1
    }
    state = AFTER
  }
}

export function validateJson(data: Uint8Array): boolean {
  "use native"
  "panics never"
  "allocations 0"
  "effects {}"
  return scan(data) >= 0
}

// The deepest nesting of arrays and objects (0 for a scalar), or -1 if
// `data` is not valid JSON.
export function jsonDepth(data: Uint8Array): number {
  "use native"
  "panics never"
  "allocations 0"
  "effects {}"
  "ensures result >= -1 && result <= MAX_DEPTH && Math.floor(result) === result"
  return scan(data)
}
