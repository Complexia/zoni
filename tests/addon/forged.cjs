// While the addon loads, SharedArrayBuffer and WebAssembly.Memory are replaced
// by constructors of plain objects (journal E28, verification of the fixes).
// A throw from ArrayBuffer's byteLength getter showed only "not an unshared
// ArrayBuffer", so the forged probes once put Bun on the fast path, where it
// read shared memory in place. Each probe must now be shown shared
// positively, so the forgery means every Uint8Array is copied (or, under
// Node, that the host's own check decides, which is right for shared memory).
// Copying a 64 MiB shared buffer takes milliseconds; reading it in place,
// microseconds: a margin of over 100x, measured as the fastest of 5 calls.
const path = require('node:path');
const lib = path.resolve(process.argv[2]);
const RealSAB = globalThis.SharedArrayBuffer, RealMem = WebAssembly.Memory;
globalThis.SharedArrayBuffer = function () { return {}; };
WebAssembly.Memory = function () { return { buffer: {} }; };
const m = require(lib);
globalThis.SharedArrayBuffer = RealSAB;
WebAssembly.Memory = RealMem;
const shared = new Uint8Array(new SharedArrayBuffer(64 << 20));
let best = Infinity;
for (let k = 0; k < 5; k++) {
  const t = process.hrtime.bigint();
  m.first(shared);
  best = Math.min(best, Number(process.hrtime.bigint() - t));
}
if (best < 1e6) {
  console.log(`shared memory read in place (${best} ns): the forged probes were trusted`);
  process.exit(1);
}
console.log('ok');
