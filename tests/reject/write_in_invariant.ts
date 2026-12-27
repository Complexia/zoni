// expect: ZT0401
function bump(a: Uint8Array): number {
  "use native"
  a[0]++
  return a[0] ?? 0
}
function viaCall(a: Uint8Array): number {
  "use native"
  return bump(a)
}
export function f(a: Uint8Array): number {
  "use native"
  let i = 0
  while (i < 3) {
    "invariant viaCall(a) >= 0"
    i++
  }
  return 1
}
