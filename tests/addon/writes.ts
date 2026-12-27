// Writes through the Node-API boundary (tests/addon/writes.cjs): the caller's
// memory is written in place, whether or not two arguments overlap.
export function copyInto(dst: Uint8Array, src: Uint8Array): number {
  "use native"
  for (let i = 0; i < src.length; i++) dst[i] = src[i]!
  return src.length
}
function put(a: Uint8Array, v: number): void {
  "use native"
  a[0] = v
}
// Writes only through a view and a call.
export function putSecond(a: Uint8Array, v: number): void {
  "use native"
  put(a.subarray(1), v)
}
// Only reads.
export function first(a: Uint8Array): number {
  "use native"
  return a[0] ?? -1
}
// Writes a copy, so its argument may be shared.
export function ownCopy(a: Uint8Array): number {
  "use native"
  const c = a.slice()
  c[0] = 9
  return a[0] ?? -1
}
// Which of the two it writes depends on `b`: both count as written.
export function either(a: Uint8Array, b: Uint8Array, second: boolean): void {
  "use native"
  let t = a
  if (second) t = b
  t[0] = 7
}
