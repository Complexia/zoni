// JSON.parse in the same harness: `node run-parse.mjs MODE FILE N`.
//   bytes   decode with a fatal TextDecoder, then JSON.parse: the same
//           input and acceptance as the validators
//   string  JSON.parse of strings decoded once before timing starts
// JSON.parse builds every object, array and string, which a validator does
// not, so this is not the same work.
import { readFileSync } from "node:fs"
const [mode, file, n] = process.argv.slice(2)
const buf = new Uint8Array(readFileSync(file))
const views = [buf, buf.subarray(0, buf.length - 1)]
const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
const texts = mode === "string" ? views.map((v) => decoder.decode(v)) : null
let valid = 0
for (let k = 0; k < Number(n); k++) {
  try {
    JSON.parse(texts ? texts[k % 2] : decoder.decode(views[k % 2]))
    valid++
  } catch {}
}
console.log(String(valid))
