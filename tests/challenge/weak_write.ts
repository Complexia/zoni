// A writer whose contract speaks of the first byte only, so `zoni challenge`
// finds the mutant that drops the second write. Kept as a regression fixture;
// do not strengthen it.
export function putPair(out: Uint8Array): void {
  "use native"
  "requires out.length === 2"
  "ensures out[0] === 3"
  out[0] = 3
  out[1] = 7
}
