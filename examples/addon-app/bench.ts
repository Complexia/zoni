// Benchmark: the native addon against the TypeScript fallback (and, for
// context, JSON.parse) on three deterministic workloads.
//
//   node bench.ts [--runs N] [--scale X]
//   bun  bench.ts [--runs N] [--scale X]
//
// The inputs come from a seeded generator, so every run on every host sees
// the same bytes (their SHA-256 is printed). Each engine validates every
// document of a workload once per run, after one warm-up run; the table
// gives the median and best throughput over the runs. Every engine's
// answers are checked against the others' before anything is timed.
//
// Machine load changes the numbers: the load average is printed before and
// after, and figures taken under load should be compared as ratios only.

import { createHash } from "node:crypto"
import { cpus, loadavg } from "node:os"
import { fallback, loadNative, type Validator } from "./validator.ts"

let runs = 7
let scale = 1
const args = process.argv.slice(2)
for (let i = 0; i < args.length; i++) {
  if (args[i] === "--runs") runs = Number(args[++i])
  else if (args[i] === "--scale") scale = Number(args[++i])
  else throw new Error(`unknown argument ${args[i]}`)
}
if (!(runs >= 1 && scale > 0)) throw new Error("--runs must be at least 1 and --scale positive")

// mulberry32: a small, fixed PRNG, so the inputs never depend on the host.
function rng(seed: number): () => number {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const WORDS = ["alpha", "beta", "gamma", "delta", "naïve", "café", "日本語", "Ünïcödé", "emoji 😀", "quote \" mark", "back\\slash", "tab\tand\nnewline", "x"]

function value(r: () => number, depth: number): unknown {
  const k = r()
  if (depth > 5 || k < 0.45) {
    const s = r()
    if (s < 0.3) return Math.floor(r() * 1e6) - 5e5
    if (s < 0.45) return Number((r() * 1e4 - 5e3).toFixed(3))
    if (s < 0.5) return r() < 0.5
    if (s < 0.53) return null
    return WORDS[Math.floor(r() * WORDS.length)]! + " " + Math.floor(r() * 1000)
  }
  if (k < 0.7) {
    const n = Math.floor(r() * 6)
    return Array.from({ length: n }, () => value(r, depth + 1))
  }
  const o: Record<string, unknown> = {}
  const n = 1 + Math.floor(r() * 6)
  for (let i = 0; i < n; i++) o[`${WORDS[Math.floor(r() * WORDS.length)]!.slice(0, 5)}_${i}`] = value(r, depth + 1)
  return o
}

const enc = new TextEncoder()

function logLine(r: () => number, i: number): Uint8Array {
  return enc.encode(
    JSON.stringify({
      ts: 1766275200000 + i * 37,
      level: ["debug", "info", "warn", "error"][Math.floor(r() * 4)],
      msg: WORDS[Math.floor(r() * WORDS.length)],
      req: { id: `r-${i}`, path: `/api/v1/items/${Math.floor(r() * 1e5)}`, status: 200 + Math.floor(r() * 4) * 100, ms: Number((r() * 250).toFixed(2)) },
      tags: [WORDS[Math.floor(r() * WORDS.length)], WORDS[Math.floor(r() * WORDS.length)]],
    }),
  )
}

function apiResponse(r: () => number, i: number): Uint8Array {
  const items = Array.from({ length: 40 + Math.floor(r() * 120) }, (_, j) => ({ id: i * 1000 + j, attrs: value(r, 1), score: r(), name: WORDS[j % WORDS.length] }))
  return enc.encode(JSON.stringify({ page: i, total: items.length, items }, null, i % 2 === 0 ? 2 : undefined))
}

function bigFile(r: () => number, bytes: number): Uint8Array {
  const parts: string[] = []
  let size = 2
  for (let i = 0; size < bytes; i++) {
    const p = JSON.stringify({ i, v: value(r, 0), w: value(r, 0) })
    parts.push(p)
    size += p.length + 1
  }
  return enc.encode(`[${parts.join(",\n")}]`)
}

const r = rng(20261221)
const workloads: { name: string; docs: Uint8Array[] }[] = [
  { name: "log lines", docs: Array.from({ length: Math.round(100_000 * scale) }, (_, i) => logLine(r, i)) },
  { name: "API responses", docs: Array.from({ length: Math.round(1_000 * scale) }, (_, i) => apiResponse(r, i)) },
  { name: "one large file", docs: [bigFile(r, Math.round(16_000_000 * scale))] },
]

const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
const jsonParse = (d: Uint8Array): boolean => {
  try {
    JSON.parse(decoder.decode(d))
    return true
  } catch {
    return false
  }
}
const native = loadNative()
const engines: { name: string; validate: (d: Uint8Array) => boolean }[] = [
  { name: "native addon (zoni)", validate: (d) => native.validateJson(d) },
  { name: "TypeScript (JIT)", validate: (d) => fallback.validateJson(d) },
  { name: "JSON.parse (context)", validate: jsonParse },
]

const host = typeof (globalThis as { Bun?: { version: string } }).Bun !== "undefined" ? `Bun ${(globalThis as unknown as { Bun: { version: string } }).Bun.version}` : `Node ${process.version}`
console.log(`${host}, ${cpus().length} × ${cpus()[0]?.model ?? "?"}`)
console.log(`load average before: ${loadavg().map((x) => x.toFixed(2)).join(" ")}`)
console.log(`runs: ${runs} (after one warm-up), scale: ${scale}`)

function mb(docs: Uint8Array[]): number {
  return docs.reduce((s, d) => s + d.length, 0) / 1e6
}

const results: Record<string, Record<string, number>> = {}
for (const w of workloads) {
  const hash = createHash("sha256")
  for (const d of w.docs) hash.update(d)
  // Every engine must give the same answers (all of these are valid).
  for (const e of engines) {
    const bad = w.docs.findIndex((d) => !e.validate(d))
    if (bad >= 0) throw new Error(`${e.name} rejects document ${bad} of ${w.name}`)
  }
  const size = mb(w.docs)
  console.log(`\n${w.name}: ${w.docs.length} documents, ${size.toFixed(1)} MB, sha256 ${hash.digest("hex").slice(0, 16)}`)
  console.log(`  ${"engine".padEnd(24)} ${"median MB/s".padStart(12)} ${"best MB/s".padStart(10)}`)
  results[w.name] = {}
  for (const e of engines) {
    const times: number[] = []
    for (let k = 0; k <= runs; k++) {
      const t0 = process.hrtime.bigint()
      let ok = 0
      for (const d of w.docs) if (e.validate(d)) ok++
      const t = Number(process.hrtime.bigint() - t0) / 1e9
      if (ok !== w.docs.length) throw new Error("answers changed between runs")
      if (k > 0) times.push(t)
    }
    times.sort((a, b) => a - b)
    const median = times[Math.floor(times.length / 2)]!
    results[w.name]![e.name] = size / median
    console.log(`  ${e.name.padEnd(24)} ${(size / median).toFixed(0).padStart(12)} ${(size / times[0]!).toFixed(0).padStart(10)}`)
  }
  const row = results[w.name]!
  console.log(`  native / TypeScript: ${(row["native addon (zoni)"]! / row["TypeScript (JIT)"]!).toFixed(2)}× (medians)`)
}
console.log(`\nload average after: ${loadavg().map((x) => x.toFixed(2)).join(" ")}`)
