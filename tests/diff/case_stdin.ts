// `-` (standard input) in a `@case` line. Checking the case used to read
// standard input, and Node reads `-` as NaN: a false mismatch. It is now
// an error.
export function n(bytes: Uint8Array): number {
  "use native"
  return bytes.length
}
// @case n -
