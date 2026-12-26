// Conformance check: the native addon and the TypeScript fallback give the
// same answer on every case of a corpus, and both match the expected one.
//
//   node compare.ts [CORPUS.tsv] [FILE...]
//
// CORPUS.tsv has lines `function<TAB>hex:BYTES<TAB>expected` (the format of
// examples/json/corpus.tsv, the default, whose expected answers come from
// JSON.parse). Each FILE is also validated by both, with no expected answer.
// Exits 1 on any disagreement, 2 if the addon cannot be loaded.

import { readFileSync } from "node:fs"
import { fileURLToPath } from "node:url"
import { fallback, loadNative, type Validator } from "./validator.ts"

let native: Validator
try {
  native = loadNative(process.env.ZONI_ADDON)
} catch (e) {
  console.error(`error: ${(e as Error).message}`)
  process.exit(2)
}
if (native.validateJson === fallback.validateJson) {
  console.error("error: the addon is the TypeScript module")
  process.exit(2)
}

const args = process.argv.slice(2)
const corpus = args[0]?.endsWith(".tsv") ? args.shift()! : fileURLToPath(new URL("../json/corpus.tsv", import.meta.url))

function unhex(h: string): Uint8Array {
  const out = new Uint8Array(h.length / 2)
  for (let i = 0; i < out.length; i++) out[i] = parseInt(h.slice(2 * i, 2 * i + 2), 16)
  return out
}

type Fn = "validateJson" | "jsonDepth"
const wrong: string[] = []
let cases = 0
let valid = 0
for (const line of readFileSync(corpus, "utf8").split("\n")) {
  if (line === "") continue
  const [fn, arg, want] = line.split("\t") as [Fn, string, string]
  if ((fn !== "validateJson" && fn !== "jsonDepth") || !arg.startsWith("hex:")) throw new Error(`bad corpus line: ${line.slice(0, 80)}`)
  const data = unhex(arg.slice(4))
  const n = String(native[fn](data))
  const t = String(fallback[fn](data))
  cases++
  if (fn === "validateJson" && n === "true") valid++
  if (n !== t || n !== want) wrong.push(`${fn} ${arg.slice(0, 60)}: native ${n}, typescript ${t}, expected ${want}`)
}
for (const f of args) {
  const data = readFileSync(f)
  for (const fn of ["validateJson", "jsonDepth"] as const) {
    const n = String(native[fn](data))
    const t = String(fallback[fn](data))
    cases++
    if (n !== t) wrong.push(`${fn} ${f}: native ${n}, typescript ${t}`)
  }
}
if (wrong.length > 0) {
  console.log(`${wrong.length} of ${cases} cases disagree:`)
  for (const w of wrong.slice(0, 20)) console.log(`  ${w}`)
  process.exit(1)
}
console.log(`${cases} cases (${valid} valid texts in the corpus): the addon and the TypeScript agree on every one, and match the expected answers`)
