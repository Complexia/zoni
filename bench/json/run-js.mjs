// Runs the benchmark driver of the TypeScript validator under Node or Bun
// (both strip types): `node run-js.mjs BENCH_TS FILE N`.
import { readFileSync } from "node:fs"
import { pathToFileURL } from "node:url"
const [mod, file, n] = process.argv.slice(2)
const { bench } = await import(pathToFileURL(mod).href)
console.log(String(bench(new Uint8Array(readFileSync(file)), Number(n))))
