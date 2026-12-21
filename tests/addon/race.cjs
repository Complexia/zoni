// Calls `race` (race.zn) on a SharedArrayBuffer while a worker flips its
// first four bytes between 0 and 0xffffffff with Atomics. Each call must see
// one snapshot: 0 (all ones) or 1042 (zeros, table[0] + 1000). Prints `ok`
// or the results seen. The conformance test runs it under Node and Bun.
//
//   node race.cjs path/to/race.node
const { Worker } = require('node:worker_threads');
const m = require(require('node:path').resolve(process.argv[2]));
const sab = new SharedArrayBuffer(1 << 20);
const data = new Uint8Array(sab);
const flag = new Int32Array(sab);
const table = new Uint8Array([42]);
const w = new Worker(`const { workerData } = require('node:worker_threads');
const u = new Int32Array(workerData);
Atomics.store(u, 1, 1);
while (Atomics.load(u, 2) === 0) { Atomics.store(u, 0, 0); Atomics.store(u, 0, -1); }`, { eval: true, workerData: sab });
while (Atomics.load(flag, 1) === 0);
const seen = {};
for (let i = 0; i < 600; i++) {
  let r;
  try { r = m.race(data, table); } catch (e) { r = `${e.constructor.name}:${e.code}`; }
  seen[r] = (seen[r] || 0) + 1;
}
Atomics.store(flag, 2, 1);
// Shared memory of every kind is accepted (and copied).
const kinds = {
  growable: new Uint8Array(new SharedArrayBuffer(8, { maxByteLength: 64 })),
  wasm: new Uint8Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer),
  disguised: new Uint8Array(Object.setPrototypeOf(new SharedArrayBuffer(8), ArrayBuffer.prototype)),
};
const bad = Object.keys(seen).filter((r) => r !== '0' && r !== '1042');
for (const [k, d] of Object.entries(kinds)) {
  if (m.race(d, table) !== 1042) bad.push(k);
}
w.on('exit', () => console.log(bad.length ? 'results ' + JSON.stringify(seen) + ' bad ' + bad.join(' ') : 'ok'));
