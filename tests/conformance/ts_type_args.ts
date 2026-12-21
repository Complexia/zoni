// `Uint8Array<ArrayBuffer>` and `Uint8Array<ArrayBufferLike>` are the same
// byte view as `Uint8Array`: the type argument only names the kind of
// buffer behind it.

export function sum(bytes: Uint8Array<ArrayBuffer>): number {
  "use native"
  let s = 0
  for (let i = 0; i < bytes.length; i++) s += bytes[i]!
  return s
}

export function at(bytes: Uint8Array<ArrayBufferLike>, i: number): number | undefined {
  "use native"
  return bytes[i]
}

export function tailSum(bytes: Uint8Array<ArrayBuffer>, from: number): number {
  "use native"
  return sum(bytes.subarray(from))
}
