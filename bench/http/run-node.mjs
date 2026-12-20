// Runs bench.ts's `bench` under Node (type stripping), timing only the call.
import { bench } from "./bench.ts"
const hex = (s) => Uint8Array.from(Buffer.from(s.replace(/^hex:/, ""), "hex"))
const [head, name, n] = process.argv.slice(2)
const t = performance.now()
const r = bench(hex(head), hex(name), Number(n))
console.error(`node-call-ms ${(performance.now() - t).toFixed(1)}`)
console.log(String(r))
