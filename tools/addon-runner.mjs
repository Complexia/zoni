// Runs a Zoni Node-API addon (`zoni build --target node`) on the batch
// protocol of node-runner.mjs, under Node or Bun:
//
//   node tools/addon-runner.mjs m.node m.d.ts < cases.tsv
//   bun  tools/addon-runner.mjs m.node m.d.ts < cases.tsv
//
// The declarations say which arguments are BigInts (64-bit `.zn`
// integers) and what type each result must have. A result of another type
// prints `type mismatch: ...`, which no other engine prints, so that the
// comparison of `String(result)` with the other engines cannot hide a
// bigint where a number was declared, or an Array for a Uint8Array.
// A Zoni trap (`code: "ZONI_TRAP"`) prints `trap: <kind>`, as the reference
// interpreter does; a rejected argument (`code: "ZONI_ARG"`) prints
// `argument error: ...`, which cannot match a trap or a JavaScript
// exception; any other exception `throw: <name>`.
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { resolve } from "node:path";

const mod = createRequire(import.meta.url)(resolve(process.argv[2]));
// name -> { params: [type], ret: type }. A function whose name is a
// reserved word is declared under another and exported with `export { a as b }`.
const declared = new Map();
const dts = readFileSync(process.argv[3], "utf8");
for (const m of dts.matchAll(/^(?:export )?declare function ([\w$]+)\((.*)\): (.*);$/gm)) {
  declared.set(m[1], { params: m[2] ? m[2].split(", ").map((p) => p.slice(p.indexOf(": ") + 2)) : [], ret: m[3] });
}
const types = new Map();
for (const m of dts.matchAll(/^export declare function ([\w$]+)\(/gm)) types.set(m[1], declared.get(m[1]));
for (const m of dts.matchAll(/^export \{ (.*) \};$/gm)) {
  for (const spec of m[1].split(", ")) {
    const [local, exported] = spec.split(" as ");
    types.set(exported, declared.get(local));
  }
}

// Whether `v` has the declared TypeScript type `t`.
function hasType(v, t) {
  if (t.endsWith(" | undefined")) return v === undefined || hasType(v, t.slice(0, -" | undefined".length));
  switch (t) {
    case "number":
    case "boolean":
    case "bigint":
      return typeof v === t;
    case "void":
      return v === undefined;
    case "Uint8Array":
      return v instanceof Uint8Array && Object.getPrototypeOf(v) === Uint8Array.prototype;
    default:
      return false;
  }
}

function describe(v) {
  if (v === null) return "null";
  if (typeof v !== "object") return typeof v;
  return Object.getPrototypeOf(v)?.constructor?.name ?? "object";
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

// What the call left in its byte arrays, where that changed: a wrong write
// is then a mismatch. Same text as `display_writes` in the interpreter.
function writes(before, after) {
  const hex = (b) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
  return after.map((a, i) => (a instanceof Uint8Array && hex(a) !== hex(before[i]) ? ` [arg ${i + 1} = hex:${hex(a)}]` : "")).join("");
}

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
for await (const line of rl) {
  if (!line) continue;
  const [fn, ...args] = line.split("\t");
  const decl = types.get(fn);
  const ts = decl?.params ?? [];
  let out;
  try {
    const vals = args.map((a, i) => parseArg(a, ts[i]));
    const before = vals.map((v) => (v instanceof Uint8Array ? v.slice() : v));
    const v = mod[fn](...vals);
    out = !decl ? "type mismatch: no declaration" : hasType(v, decl.ret) ? String(v) + writes(before, vals) : `type mismatch: declared ${decl.ret}, got ${describe(v)} ${String(v)}`;
  } catch (e) {
    if (e?.code === "ZONI_TRAP") out = `trap: ${e.message.replace(/^zoni trap: /, "")}`;
    else if (e?.code === "ZONI_ARG") out = `argument error: ${e.message}`;
    else out = `throw: ${e?.name ?? e}`;
  }
  process.stdout.write(out + "\n");
}
