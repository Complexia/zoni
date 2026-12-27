// A contract clause never runs in the compiled code, so it cannot call a
// function that writes.
// expect: ZT0401
function bump(a: Uint8Array): number {
  "use native"
  a[0]++
  return a[0] ?? 0
}
export function f(a: Uint8Array): number {
  "use native"
  "ensures bump(a) > 0"
  return 1
}
