// TypeScript says `bytes[i]` is a number. At run time it can be undefined.
// expect: ZT0302
export function first(bytes: Uint8Array): number {
  "use native"
  const b: number = bytes[0]
  return b
}
