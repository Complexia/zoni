// The contract of weak_write.ts, stated for both bytes: every mutant is killed.
export function putPair(out: Uint8Array): void {
  "use native"
  "requires out.length === 2"
  "ensures out[0] === 3 && out[1] === 7"
  "effects { mutate(out) }"
  "panics never"
  out[0] = 3
  out[1] = 7
}
