// Runs bench.ts's `bench` under Node or Bun (both strip TypeScript types).
import { bench } from "./bench.ts"
const hex = (s) => Uint8Array.from(Buffer.from(s.replace(/^hex:/, ""), "hex"))
const [buf, n] = process.argv.slice(2)
console.log(String(bench(hex(buf), Number(n))))
