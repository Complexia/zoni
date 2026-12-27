// Calls writes.ts as an addon, next to the same functions in JavaScript, and
// prints `ok` or what differs. The conformance test runs it under Node and Bun.
//
//   node writes.cjs path/to/writes.node
const m = require(require('node:path').resolve(process.argv[2]));
const js = {
  copyInto(dst, src) { for (let i = 0; i < src.length; i++) dst[i] = src[i]; return src.length; },
  putSecond(a, v) { a.subarray(1)[0] = v; },
  first(a) { return a[0] ?? -1; },
  ownCopy(a) { return a[0] ?? -1; },
  either(a, b, second) { (second ? b : a)[0] = 7; },
};
const bad = [];
// Each case makes its arguments over a buffer of its own; the whole buffer is
// compared, so a write outside the view shows too.
const same = (name, f, make) => {
  const bytes = () => Uint8Array.from({ length: 16 }, (_, i) => i + 1);
  const a = bytes(), b = bytes();
  const x = m[f](...make(a)), y = js[f](...make(b));
  if (x !== y || Buffer.compare(a, b) !== 0) bad.push(`${name}: ${x} ${Buffer.from(a).toString('hex')}, not ${y} ${Buffer.from(b).toString('hex')}`);
};
same('apart', 'copyInto', (a) => [a.subarray(0, 4), a.subarray(8, 12)]);
same('same array', 'copyInto', (a) => [a, a]);
same('overlap up', 'copyInto', (a) => [a.subarray(1), a.subarray(0, 8)]);
same('overlap down', 'copyInto', (a) => [a, a.subarray(1)]);
same('short destination', 'copyInto', (a) => [a.subarray(4, 6), a.subarray(8)]);
same('empty destination', 'copyInto', (a) => [a.subarray(4, 4), a]);
same('detached empty', 'copyInto', (a) => [new Uint8Array(0), a]);
same('buffer', 'copyInto', (a) => [Buffer.from(a.buffer, 2, 5), a.subarray(9)]);
same('through a call', 'putSecond', (a) => [a.subarray(3, 6), 300]);
same('no second element', 'putSecond', (a) => [a.subarray(3, 4), 300]);
same('large', 'putSecond', (a) => [a, 1e300]);
same('own copy', 'ownCopy', (a) => [a]);
same('either', 'either', (a) => [a, a.subarray(5), true]);

// A buffer that is, or may be, shared with another thread is copied before a
// call that only reads it. A write to the copy would be lost, so it is refused.
const shared = new Uint8Array(new SharedArrayBuffer(4));
shared[0] = 5;
const kinds = {
  shared,
  growable: new Uint8Array(new SharedArrayBuffer(4, { maxByteLength: 64 })),
  wasm: new Uint8Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer),
  disguised: new Uint8Array(Object.setPrototypeOf(new SharedArrayBuffer(4), ArrayBuffer.prototype)),
};
const refused = (name, f) => {
  try { f(); bad.push(`${name}: not refused`); } catch (e) {
    if (!(e instanceof TypeError) || e.code !== 'ZONI_ARG' || !/unshared/.test(e.message)) bad.push(`${name}: ${e}`);
  }
};
for (const [k, s] of Object.entries(kinds)) {
  refused(`${k} dst`, () => m.copyInto(s, new Uint8Array([1])));
  refused(`${k} view`, () => m.putSecond(s, 1));
  refused(`${k} either`, () => m.either(new Uint8Array(1), s, false));
  if (k !== 'shared' && s[0] !== 0) bad.push(`${k}: written`);
  const d = new Uint8Array(2);
  m.copyInto(d, s.subarray(0, 2));
  if (d[0] !== s[0]) bad.push(`${k} src: ${d}`);
}
if (shared[0] !== 5 || m.first(shared) !== 5 || m.ownCopy(shared) !== 5) bad.push('shared: read');
// A refused call has written nothing, whichever argument is at fault.
const d = new Uint8Array([1, 2]);
refused('second argument', () => m.either(d, shared, false));
if (d[0] !== 1) bad.push('written before the check');
console.log(bad.length ? bad.join('\n') : 'ok');
