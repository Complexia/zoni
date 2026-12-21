
// The benchmark driver, appended to examples/json/json.ts by run.py: validate
// `data` `iterations` times, every other time without its last byte (which
// makes it invalid, but only at the very end), so no call can be hoisted.
// @numbers bench 0 1 2 3
export function bench(data: Uint8Array, iterations: number): number {
  "use native"
  let valid = 0
  for (let k = 0; k < iterations; k++) {
    if (validateJson(data.subarray(0, data.length - (k % 2)))) valid++
  }
  return valid
}
