// expect: ZT0401
export function f(out: Uint8Array): void {
  "use native"
  "effects { mutate(other) }"
  out[0] = 1
}
