// Exercises the Node-API boundary of an addon built from zn_boundary.zn;
// the conformance test runs it under Node and Bun and compares the output
// with boundary.expected.
//
//   node boundary.cjs path/to/zn_boundary.node
const m = require(require('node:path').resolve(process.argv[2]));
const out = [];
const t = (s, f) => { try { const v = f(); out.push(`${s} = ${typeof v === 'bigint' ? v + 'n' : v instanceof Uint8Array ? 'U8[' + v + ']' : JSON.stringify(v)}`); } catch (e) { out.push(`${s} ! ${e.constructor.name}:${e.code}:${e.message}`); } };
t('add32 1 2', () => m.add32(1, 2)); t('add32 overflow', () => m.add32(2147483647, 1)); t('add32 1.5', () => m.add32(1.5, 1));
t('add32 -0', () => m.add32(-0, 0)); t('add32 2^31', () => m.add32(2147483648, 0)); t('add32 NaN', () => m.add32(NaN, 0));
t('add32 bigint', () => m.add32(1n, 2)); t('mul64', () => m.mul64(4294967296n, 4294967295n)); t('mul64 ovf', () => m.mul64(4294967296n, 4294967296n));
t('mul64 num', () => m.mul64(1, 2n)); t('mul64 neg', () => m.mul64(-1n, 2n)); t('mul64 2^64', () => m.mul64(2n**64n, 1n));
t('neg min', () => m.neg(-(2n**63n))); t('neg', () => m.neg(5n)); t('small', () => m.small(255, -32768)); t('small 256', () => m.small(256, 0));
t('find', () => m.find(Buffer.from('hello'), 108)); t('find none', () => m.find(Buffer.from('hello'), 1));
t('at oob', () => m.at(new Uint8Array(3), 3n)); t('at', () => m.at(new Uint8Array([9,8,7]), 2n));
t('copy', () => m.copy(new Uint8Array([1,2,3]).subarray(1))); t('copy empty', () => m.copy(new Uint8Array(0)));
t('both', () => m.both(true, 1));
const shared = new Uint8Array(new SharedArrayBuffer(16)); shared[9] = 42;
t('find shared', () => m.find(shared, 42));
const gone = new Uint8Array([1, 2, 3]); structuredClone(gone.buffer, { transfer: [gone.buffer] });
t('find detached', () => m.find(gone, 1)); t('at detached', () => m.at(gone, 0n));
t('find clamped', () => m.find(new Uint8ClampedArray(4), 0)); t('find dataview', () => m.find(new DataView(new ArrayBuffer(4)), 0));
t('add32 extra', () => m.add32(1, 2, 3)); t('add32 missing', () => m.add32(1));
t('copy offset', () => m.copy(new Uint8Array(new ArrayBuffer(8), 6, 2).fill(5)));
const big = new Uint8Array(1 << 20).fill(1); t('copy big', () => m.copy(big).length);
// Shared memory of every kind (copied; tests/addon/race.cjs checks that).
const gsab = new Uint8Array(new SharedArrayBuffer(4, { maxByteLength: 64 })); gsab.buffer.grow(12); gsab[11] = 42;
t('find growable shared', () => m.find(gsab, 42));
const wasm = new Uint8Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer); wasm[700] = 42;
t('find shared wasm', () => m.find(wasm, 42));
t('find disguised shared', () => m.find(new Uint8Array(Object.setPrototypeOf(shared.buffer, ArrayBuffer.prototype)), 42));
const rab = new ArrayBuffer(4, { maxByteLength: 64 }); const tracking = new Uint8Array(rab); rab.resize(10); tracking[8] = 42;
t('find resizable', () => m.find(tracking, 42));
// Names: an own `__proto__` property, and reserved words.
t('__proto__', () => [Object.getPrototypeOf(m) === Object.prototype, Object.hasOwn(m, '__proto__'), m.__proto__(1)]);
t('delete', () => m.delete(5, 2)); t('zoni_delete', () => m.zoni_delete(1, 2));
t('exports', () => Object.keys(m).join());
// Worker threads share the library but not its run-time state.
const { Worker } = require('node:worker_threads');
const code = `const { parentPort, workerData } = require('node:worker_threads');
const m = require(workerData.lib);
let ok = 0, traps = 0;
const buf = new Uint8Array(4096).fill(workerData.k);
for (let i = 0; i < 3000; i++) {
  try {
    if (i % 3 === 0) m.add32(2147483647, 1);
    else { const c = m.copy(buf); if (c[100] === workerData.k && m.add32(i, workerData.k) === i + workerData.k) ok++; }
  } catch (e) { if (e.code === 'ZONI_TRAP') traps++; }
}
parentPort.postMessage(ok + '/' + traps);`;
const lib = require('node:path').resolve(process.argv[2]);
Promise.all([0, 1, 2, 3].map((k) => new Promise((res, rej) => {
  const w = new Worker(code, { eval: true, workerData: { lib, k } });
  w.on('message', res);
  w.on('error', rej);
}))).then((r) => {
  out.push('workers ' + r.join(' '));
  console.log(out.join('\n'));
});
