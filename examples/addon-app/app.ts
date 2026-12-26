// Validate JSON files.
//
//   node app.ts [--engine auto|native|typescript] FILE...
//   bun  app.ts [--engine auto|native|typescript] FILE...
//
// For each file, prints `valid    depth N  FILE` or `invalid           FILE`.
// A summary (engine, counts, bytes and time) goes to stderr. Exits 0 if
// every file is valid, 1 if any is not, 2 on a usage or read error.
// `-` reads standard input.

import { readFileSync } from "node:fs"
import { choose, type Choice } from "./validator.ts"

function usage(msg: string): never {
  console.error(`${msg}\nusage: app.ts [--engine auto|native|typescript] FILE...`)
  process.exit(2)
}

const files: string[] = []
let choice: Choice | undefined
const args = process.argv.slice(2)
for (let i = 0; i < args.length; i++) {
  const a = args[i]!
  if (a === "--engine") {
    const v = args[++i]
    if (v !== "auto" && v !== "native" && v !== "typescript") usage(`--engine takes auto, native or typescript`)
    choice = v
  } else if (a.startsWith("--") && a !== "--") {
    usage(`unknown option ${a}`)
  } else {
    files.push(a)
  }
}
if (files.length === 0) usage("no files")

let chosen: ReturnType<typeof choose>
try {
  chosen = choose(choice)
} catch (e) {
  console.error(`error: ${(e as Error).message}`)
  process.exit(2)
}
const { engine, validator } = chosen
let valid = 0
let bytes = 0
let ns = 0n
for (const f of files) {
  let data: Uint8Array
  try {
    data = f === "-" ? readFileSync(0) : readFileSync(f)
  } catch (e) {
    console.error(`error: ${(e as Error).message}`)
    process.exit(2)
  }
  const t0 = process.hrtime.bigint()
  const depth = validator.jsonDepth(data)
  ns += process.hrtime.bigint() - t0
  bytes += data.length
  if (depth >= 0) {
    valid++
    console.log(`valid    depth ${String(depth).padEnd(3)} ${f}`)
  } else {
    console.log(`invalid           ${f}`)
  }
}
const ms = Number(ns) / 1e6
console.error(`${engine}: ${files.length} file(s), ${valid} valid, ${files.length - valid} invalid; ${bytes} bytes validated in ${ms.toFixed(3)} ms`)
process.exit(valid === files.length ? 0 : 1)
