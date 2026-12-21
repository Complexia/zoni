// Worker threads that each copy a large buffer through the addon
// (`copy` of zn_boundary.zn) and exit must not leave their arenas behind:
// prints `ok` if the process grew by less than a quarter of what they
// allocated, else the growth. The conformance test runs it under Node and Bun.
//
//   node workers.cjs path/to/zn_boundary.node
const { Worker } = require('node:worker_threads');
const lib = require('node:path').resolve(process.argv[2]);
const N = 16, SIZE = 24 << 20;
const code = `const { parentPort, workerData } = require('node:worker_threads');
const m = require(workerData.lib);
parentPort.postMessage(m.copy(new Uint8Array(workerData.SIZE).fill(1)).length);`;
const one = () => new Promise((res, rej) => {
  const w = new Worker(code, { eval: true, workerData: { lib, SIZE } });
  w.on('message', (n) => { if (n !== SIZE) rej(new Error('copied ' + n)); });
  w.on('error', rej);
  w.on('exit', res);
});
(async () => {
  await one();
  const rss0 = process.memoryUsage().rss;
  for (let i = 0; i < N; i++) await one();
  const grew = process.memoryUsage().rss - rss0;
  console.log(grew < (N * SIZE) / 4 ? 'ok' : `grew ${(grew / 1048576).toFixed(0)} MiB for ${N} workers of ${SIZE >> 20} MiB`);
})().catch((e) => { console.error(e); process.exit(1); });
