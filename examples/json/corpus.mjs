// A deterministic corpus of JSON test inputs, and the oracle that says what
// `validateJson` and `jsonDepth` should return for each.
//
//   node examples/json/corpus.mjs fixed > examples/json/corpus.tsv
//   node examples/json/corpus.mjs full  > out/json-full.tsv
//
// Each output line is `function<TAB>hex:<bytes><TAB>expected`. The oracle is
// Node itself: a fatal UTF-8 `TextDecoder` (with `ignoreBOM: true`, so a byte
// order mark reaches `JSON.parse`, which rejects it) followed by
// `JSON.parse`. Together they accept exactly the RFC 8259 texts that are
// well-formed UTF-8. The validator rejects texts nested deeper than 256 (RFC
// 8259 section 9), so for those the expected answer is "invalid" whatever
// `JSON.parse` says; the depth is computed here independently.
//
// "fixed" is a few thousand cases for `cargo test`; "full" adds every input of
// one and two bytes, every two-byte sequence inside a string, and many more
// generated, truncated and mutated documents.

export const MAX_DEPTH = 256

const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })

// The nesting depth of a text JSON.parse accepted: brackets outside strings.
function depthOf(text) {
  const t = text.replace(/"(?:[^"\\]|\\.)*"/g, '""')
  let depth = 0
  let deepest = 0
  for (const ch of t) {
    if (ch === "[" || ch === "{") deepest = Math.max(deepest, ++depth)
    else if (ch === "]" || ch === "}") depth--
  }
  return deepest
}

export function oracle(bytes) {
  let text
  try {
    text = decoder.decode(bytes)
    JSON.parse(text)
  } catch {
    return { valid: false, depth: -1 }
  }
  const d = depthOf(text)
  if (d > MAX_DEPTH) return { valid: false, depth: -1, tooDeep: true }
  return { valid: true, depth: d }
}

export function expected(fn, bytes) {
  const o = oracle(bytes)
  if (fn === "validateJson") return String(o.valid)
  if (fn === "jsonDepth") return String(o.depth)
  throw new Error(fn)
}

// xorshift64*, so the corpus is the same everywhere.
class Rng {
  constructor(seed) {
    this.s = BigInt(seed) || 1n
  }
  next() {
    let x = this.s
    x ^= x >> 12n
    x ^= (x << 25n) & 0xffffffffffffffffn
    x ^= x >> 27n
    this.s = x
    return Number(((x * 0x2545f4914f6cdd1dn) & 0xffffffffffffffffn) >> 11n) / 2 ** 53
  }
  below(n) {
    return Math.floor(this.next() * n)
  }
  pick(a) {
    return a[this.below(a.length)]
  }
}

const enc = new TextEncoder()
const bytesOf = (s) => (typeof s === "string" ? enc.encode(s) : Uint8Array.from(s))
const cat = (...parts) => {
  const bs = parts.map(bytesOf)
  const out = new Uint8Array(bs.reduce((n, b) => n + b.length, 0))
  let k = 0
  for (const b of bs) {
    out.set(b, k)
    k += b.length
  }
  return out
}

// --- Valid documents -------------------------------------------------------

const WS = [" ", "\t", "\n", "\r"]
// Characters at UTF-8 length and range boundaries, escapes and controls.
const CHARS = [
  "a", "Z", "0", " ", "~", "\x7f", "\u0080", "é", "\u07ff", "\u0800", "€", "\ud7ff", "\ue000", "\ufeff", "\uffff",
  "\u{10000}", "😀", "\u{10ffff}", "\u2028", "\u2029",
]
const ESCAPES = ['\\"', "\\\\", "\\/", "\\b", "\\f", "\\n", "\\r", "\\t", "\\u0000", "\\u001F", "\\uABCD", "\\uffff", "\\ud800", "\\udfff", "\\ud83d\\ude00", "\\uDBFF\\uDFFF"]
const NUMBERS = ["0", "-0", "1", "-1", "0.5", "-0.0", "1e5", "1E+5", "1e-5", "12.34e-56", "-9007199254740993", "1e400", "123456789012345678901234567890", "0e0", "0.0E-0", "2.5E+0001"]

function ws(r) {
  let s = ""
  while (r.below(4) === 0) s += r.pick(WS)
  return s
}

function str(r) {
  let s = '"'
  const n = r.below(8)
  for (let k = 0; k < n; k++) s += r.below(3) === 0 ? r.pick(ESCAPES) : r.pick(CHARS)
  return s + '"'
}

function num(r) {
  if (r.below(2) === 0) return r.pick(NUMBERS)
  let s = r.below(3) === 0 ? "-" : ""
  s += r.below(4) === 0 ? "0" : String(1 + r.below(9)) + "0123456789".slice(0, r.below(6))
  if (r.below(3) === 0) s += "." + String(r.below(1000))
  if (r.below(3) === 0) s += r.pick(["e", "E"]) + r.pick(["", "+", "-"]) + String(r.below(400))
  return s
}

function value(r, depth) {
  const k = r.below(depth > 6 ? 5 : 8)
  if (k === 0) return r.pick(["true", "false", "null"])
  if (k === 1 || k === 2) return num(r)
  if (k === 3 || k === 4) return str(r)
  const n = r.below(5)
  const items = []
  if (k % 2 === 0) {
    for (let j = 0; j < n; j++) items.push(ws(r) + value(r, depth + 1) + ws(r))
    return "[" + (items.join(",") || ws(r)) + "]"
  }
  for (let j = 0; j < n; j++) items.push(ws(r) + str(r) + ws(r) + ":" + ws(r) + value(r, depth + 1) + ws(r))
  return "{" + (items.join(",") || ws(r)) + "}"
}

function documents(r, count) {
  const out = []
  for (let k = 0; k < count; k++) out.push(ws(r) + value(r, 0) + ws(r))
  return out
}

// Nesting of `depth` containers whose kinds follow `kinds(level)` (true for an
// object), around `inner`.
function nest(depth, kinds, inner = "0") {
  let open = ""
  let close = ""
  for (let l = 0; l < depth; l++) {
    open += kinds(l) ? '{"k":' : "["
    close = (kinds(l) ? "}" : "]") + close
  }
  return open + inner + close
}

// --- The corpus ------------------------------------------------------------

export function corpus(mode) {
  const full = mode === "full"
  const r = new Rng(20261221)
  const cases = []
  const add = (b, all = false) => {
    const bytes = bytesOf(b)
    cases.push(["validateJson", bytes])
    if (all) cases.push(["jsonDepth", bytes])
  }

  // Every input of one byte, and of two bytes in full mode.
  for (let a = 0; a < 256; a++) add([a], a < 128)
  if (full) for (let a = 0; a < 256; a++) for (let b = 0; b < 256; b++) add([a, b])
  else for (let k = 0; k < 512; k++) add([r.below(256), r.below(256)])

  // Hand-written cases: each part of the grammar, valid and invalid.
  const hand = [
    "", " ", "\t\n\r ", "null", "true", "false", "nul", "tru", "fals", "nulll", "truee", "falsee", "True", "NULL", "NaN", "Infinity", "-Infinity", "undefined",
    "0", "-0", "+0", "00", "01", "-01", "1.", ".1", "-.1", "1.e1", "1e", "1e+", "1E-", "1e1.5", "0x10", "1_000", "--1", "-", "1 2", "[1 2]", "0.0", "-0.0e-0",
    '""', '"', '"\\"', '"\\', '"a', 'a"', "'a'", '"\\x41"', '"\\U0041"', '"\\u004"', '"\\u004G"', '"\\u0041"', '"\\ud800"', '"\\udc00"', '"\\ud800\\udc00"', '"\\uDFFF\\uD800"',
    '"\\0"', '"\\a"', '"\\v"', '"\\e"', '"\\ "', '"\\/"', '"tab\there"', '"nl\nhere"', '"del\x7fok"',
    "[]", "{}", "[ ]", "{ }", "[", "]", "{", "}", "[}", "{]", "[[]", "[]]", "[,]", "[1,]", "[,1]", "[1,,2]", "[1;2]", "{,}", '{"a"}', '{"a":}', '{"a" 1}', '{"a":1,}', '{,"a":1}',
    '{"a":1 "b":2}', '{1:2}', "{a:1}", '{"a":1}', '{"a":1,"a":2}', '{"":""}', '{"a":[{"b":{}}]}', '[{"a":[]},{}]', "[]x", "[] []", "{}{}", " [ 1 , 2 ] ", "[\n1\t,\r2\n]",
    "\ufeff1", "\ufeff[]", "1\ufeff", "\u00a01", "1\u00a0", "\v1", "\f1", "1\v", "\u20281", "\u3000[]", "[1,\u00a02]", "/*c*/1", "1//c", "#1",
  ]
  for (const s of hand) add(s, true)
  for (const d of [cat([0xef, 0xbb, 0xbf], "{}"), [0xfe, 0xff, 0, 0x31], [0xff, 0xfe, 0x31, 0], [0, 0x31], [0x31, 0], cat('"', [0], '"')]) add(d, true)

  // Every byte after a backslash, and in each position of a \u escape.
  for (let b = 0; b < 256; b++) add(cat('"\\', [b], '"'))
  for (let p = 0; p < 4; p++) {
    for (let b = 0; b < 256; b += full ? 1 : 3) {
      const h = [0x30, 0x41, 0x61, 0x66]
      h[p] = b
      add(cat('["\\u', h, '"]'))
    }
  }

  // Every byte as the only content of a string, and next to a valid
  // character, plus UTF-8 sequences at each boundary of RFC 3629's table.
  for (let b = 0; b < 256; b++) {
    add(cat('"', [b], '"'))
    add(cat('["é', [b], '"]'))
  }
  const leads = [0x80, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xf7, 0xf8, 0xfb, 0xfc, 0xfe, 0xff]
  const conts = [0x00, 0x22, 0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc2, 0xff]
  const edges = [0x7f, 0x80, 0xbf, 0xc0]
  for (const a of leads) {
    for (const b of full ? conts : conts.filter((x) => x >= 0x7f && x <= 0xc0)) {
      add(cat('"', [a, b], '"'))
      if (a < 0xe0 && !full) continue
      for (const c of full ? conts : edges) {
        add(cat('"', [a, b, c], '"'))
        if (a < 0xf0 && !full) continue
        for (const d of full ? conts : edges) add(cat('"', [a, b, c, d], '"'))
      }
    }
  }
  if (full) for (let a = 0x80; a < 256; a++) for (let b = 0; b < 256; b++) add(cat('"', [a, b, 0x80, 0x80], '"'))
  // Raw UTF-8 outside a string is never valid.
  for (const s of ["é", "[é]", "{é:1}", "1é", "😀"]) add(s)

  // Numbers: every combination of sign, integer, fraction and exponent parts.
  for (const sign of ["", "-", "+"]) {
    for (const int of ["", "0", "00", "01", "1", "19", "-"]) {
      for (const frac of ["", ".", ".0", ".09", "..", ".e"]) {
        for (const exp of ["", "e", "E", "e+", "e-", "e1", "E+1", "e-01", "e+-1", "ee1", "e1.0"]) {
          const s = sign + int + frac + exp
          add(s, true)
          add("[" + s + "]")
          if (full) add('{"n":' + s + " }")
        }
      }
    }
  }

  // Nesting: depths around the 32-level words and the 256 limit, every kind
  // of container mix, and a wrong closer at each level.
  const depths = full ? [...Array(300).keys()].concat([400, 512, 1000, 5000, 100000]) : [1, 2, 31, 32, 33, 63, 64, 65, 128, 129, 255, 256, 257]
  for (const d of depths) {
    const mixes = [() => false, () => true, (l) => l % 2 === 0, (l) => Math.floor(l / 32) % 2 === 1, (l) => ((l * 2654435761) >>> 7) % 3 === 0]
    for (const kinds of full || d < 128 ? mixes : mixes.slice(2, 4)) {
      const doc = nest(d, kinds)
      add(doc, true)
      add(doc.slice(0, -1), d < 40)
      add(nest(d, kinds, "[]"), true)
      add(nest(d, kinds, "{}"))
    }
    // The wrong closer at one level, chosen at random, then at the levels
    // around a word boundary.
    const kinds = (l) => ((l * 40503) >>> 3) % 2 === 0
    const doc = nest(d, kinds)
    const closers = []
    for (let k = 0; k < doc.length; k++) if (doc[k] === "]" || doc[k] === "}") closers.push(k)
    const levels = new Set((full || d < 128 ? [r.below(d), 0, d - 1, d - 31, d - 32, d - 33, d - 64, 31, 32, 33] : [r.below(d), 0, d - 1, d - 32, 32]).filter((x) => x >= 0 && x < d))
    for (const lv of levels) {
      const k = closers[lv]
      const swapped = doc.slice(0, k) + (doc[k] === "]" ? "}" : "]") + doc.slice(k + 1)
      add(swapped)
    }
    // An object closed where a key is due, at depth d.
    add(nest(d, () => false, "{"))
    add(nest(d, () => false, '{"a"'))
    add(nest(d, () => false, '{"a":'))
    add(nest(d, () => true, "1,2"))
  }

  // Generated documents, every prefix of some, and byte mutations.
  const docs = documents(r, full ? 6000 : 120)
  for (const d of docs) add(d, true)
  for (const d of full ? docs.slice(0, 400) : docs.filter((x) => x.length < 120).slice(0, 10)) {
    const b = bytesOf(d)
    for (let k = 0; k < b.length; k++) add(b.slice(0, k))
  }
  const interesting = [0x00, 0x09, 0x0a, 0x20, 0x22, 0x2c, 0x2d, 0x2e, 0x30, 0x31, 0x3a, 0x45, 0x5b, 0x5c, 0x5d, 0x65, 0x75, 0x7b, 0x7d, 0x7f, 0x80, 0xbf, 0xc0, 0xe0, 0xed, 0xf0, 0xf4, 0xff]
  for (const d of docs) {
    const b = bytesOf(d)
    for (let m = 0; m < (full ? 40 : 4); m++) {
      const k = r.below(b.length)
      const v = r.below(2) === 0 ? r.pick(interesting) : r.below(256)
      const op = r.below(4)
      let out
      if (op === 0) {
        out = Uint8Array.from(b)
        out[k] = v
      } else if (op === 1) out = cat(b.slice(0, k), [v], b.slice(k))
      else if (op === 2) out = cat(b.slice(0, k), b.slice(k + 1))
      else out = cat(b.slice(0, k), b.slice(k, k + 1 + r.below(4)), b.slice(k))
      add(out, m === 0)
    }
  }
  return cases
}

const hex = (b) => Buffer.from(b).toString("hex")

if (import.meta.url === `file://${process.argv[1]}`) {
  const mode = process.argv[2] ?? "fixed"
  const lines = []
  const seen = new Set()
  for (const [fn, bytes] of corpus(mode)) {
    const key = `${fn}\thex:${hex(bytes)}`
    if (seen.has(key)) continue
    seen.add(key)
    lines.push(`${key}\t${expected(fn, bytes)}`)
  }
  process.stdout.write(lines.join("\n") + "\n")
}
