// Runs a Zoni Node-API addon (`zoni build --target node`) on the batch
// protocol of node-runner.mjs, under Node or Bun:
//
//   node tools/addon-runner.mjs m.node m.d.ts < cases.tsv
//   bun  tools/addon-runner.mjs m.node m.d.ts < cases.tsv
//
// The declarations say which arguments are BigInts (64-bit `.zn`
// integers). A Zoni trap (`code: "ZONI_TRAP"`) prints `trap: <kind>`, as the
// reference interpreter does; any other exception `throw: <name>`.
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { resolve } from "node:path";

const mod = createRequire(import.meta.url)(resolve(process.argv[2]));
const types = new Map();
for (const m of readFileSync(process.argv[3], "utf8").matchAll(/^export declare function ([\w$]+)\((.*)\): .*;$/gm)) {
  types.set(m[1], m[2] ? m[2].split(", ").map((p) => p.slice(p.indexOf(": ") + 2)) : []);
}

function parseArg(a, t) {
  if (t === "bigint") return BigInt(a);
  if (a.startsWith("hex:")) {
    const h = a.slice(4).replace(/[\s_]/g, "");
    const out = new Uint8Array(h.length / 2);
    for (let i = 0; i < out.length; i++) out[i] = parseInt(h.slice(2 * i, 2 * i + 2), 16);
    return out;
  }
  if (a.startsWith("@")) return new Uint8Array(readFileSync(a.slice(1)));
  if (a === "true") return true;
  if (a === "false") return false;
  return Number(a);
}

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
for await (const line of rl) {
  if (!line) continue;
  const [fn, ...args] = line.split("\t");
  const ts = types.get(fn) ?? [];
  let out;
  try {
    out = String(mod[fn](...args.map((a, i) => parseArg(a, ts[i]))));
  } catch (e) {
    out = e?.code === "ZONI_TRAP" ? `trap: ${e.message.replace(/^zoni trap: /, "")}` : `throw: ${e?.name ?? e}`;
  }
  process.stdout.write(out + "\n");
}
