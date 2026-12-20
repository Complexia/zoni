// Content sniffing (examples/binary/sniff.ts) as a benchmark: classify a
// 10,000-byte buffer `iterations` times. Each call sees a view starting at a
// different offset, so the call cannot be hoisted out of the loop.

export function looksBinary(data: Uint8Array): boolean {
  "use native"
  const n = Math.min(data.length, 8000)
  let control = 0
  for (let k = 0; k < n; k++) {
    const c = data[k]!
    if (c === 0) return true
    if (c < 9 || (c > 13 && c < 32) || c === 127) control++
  }
  return n > 0 && control / n > 0.3
}

// @numbers bench 0 1 2 3 10
export function bench(buf: Uint8Array, iterations: number): number {
  "use native"
  let hits = 0
  for (let i = 0; i < iterations; i++) {
    if (looksBinary(buf.subarray(i % 1024, buf.length))) hits++
  }
  return hits
}
