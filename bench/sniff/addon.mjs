// In-process timing of `looksBinary` called from JavaScript: the TypeScript
// itself (JIT-compiled by the host) against the Zoni Node-API addon built
// from the same file, so every addon call crosses the boundary. Run by
// run_addon.py under Node and Bun.
//
//   node addon.mjs bench.node <buffer file> <iterations> <runs>
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { looksBinary } from "./bench.ts";

const [lib, file, n, runs] = process.argv.slice(2);
const addon = createRequire(import.meta.url)(resolve(lib));
const buf = new Uint8Array(readFileSync(file));
const N = Number(n);

const variants = {
  "TypeScript, JIT-compiled by the host": () => {
    let hits = 0;
    for (let i = 0; i < N; i++) if (looksBinary(buf.subarray(i % 1024, buf.length))) hits++;
    return hits;
  },
  "Zoni addon, called once per buffer": () => {
    let hits = 0;
    for (let i = 0; i < N; i++) if (addon.looksBinary(buf.subarray(i % 1024, buf.length))) hits++;
    return hits;
  },
  "Zoni addon, whole loop native (`bench`)": () => addon.bench(buf, N),
};

const rows = [];
for (const [name, run] of Object.entries(variants)) {
  const expect = run(); // warm-up, and the count every run must reproduce
  const times = [];
  for (let r = 0; r < Number(runs); r++) {
    const t0 = performance.now();
    const hits = run();
    times.push(performance.now() - t0);
    if (hits !== expect) throw new Error(`${name}: ${hits} != ${expect}`);
  }
  times.sort((a, b) => a - b);
  rows.push({ name, hits: expect, min: times[0], median: times[times.length >> 1], max: times.at(-1) });
}
console.log(JSON.stringify(rows));
