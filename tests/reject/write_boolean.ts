// expect: ZT0301
export function f(out: Uint8Array): void {
  "use native"
  out[0] = out.length > 3
}
