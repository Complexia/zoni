// Reference runner: executes the original TypeScript under Node (type
// stripping) so its results can be compared with the Zoni interpreter and
// native executables.
//
//   node tools/node-runner.mjs module.ts < cases.tsv
//
// Each input line is `function<TAB>arg<TAB>arg...` using the same argument
// syntax as `zoni run`. Each output line is `String(result)`, or
// `throw: <name>` if the call threw.
import { pathToFileURL } from "node:url";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const mod = await import(pathToFileURL(process.argv[2]).href);

function parseArg(a) {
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
  let out;
  try {
    const vals = args.map(parseArg);
    const before = vals.map((v) => (v instanceof Uint8Array ? v.slice() : v));
    out = String(mod[fn](...vals)) + writes(before, vals);
  } catch (e) {
    out = `throw: ${e?.name ?? e}`;
  }
  process.stdout.write(out + "\n");
}
