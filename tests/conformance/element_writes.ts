// Writing to byte arrays: `a[i] = v`, `a[i] op= v`, `a[i]++`. The engines
// compare what is left in every argument, not only the result.
// c-only: JavaScript arrays may overlap, which Rust borrows cannot express

// @numbers put 0 -0 1 2 3 4 -1 0.5 1e9 4294967296 NaN Infinity -Infinity
export function put(out: Uint8Array, i: number, v: number): void {
  "use native";
  // Out of range, negative, fractional and NaN indices store nothing.
  out[i] = v;
}

// ToUint8: truncated, modulo 256; NaN and the infinities store 0.
// @case low hex:ffff 256
// @case low hex:ffff -1
// @case low hex:ffff -1.9
// @case low hex:ffff 255.99
// @case low hex:ffff 4294967295.5
// @case low hex:ffff 1e300
// @case low hex:ffff -0.5
// @case low hex:ffff 18446744073709551615
export function low(out: Uint8Array, v: number): number {
  "use native";
  out[0] = v;
  const r = out[0];
  return r === undefined ? -1 : r;
}

export function writeBe(out: Uint8Array, pos: number, word: number): void {
  "use native";
  out[pos] = word >>> 24;
  out[pos + 1] = word >>> 16;
  out[pos + 2] = word >>> 8;
  out[pos + 3] = word;
}

export function fill(out: Uint8Array, v: number): number {
  "use native";
  for (let i = 0; i < out.length; i++) out[i] = v + i;
  return out.length;
}

export function reverse(a: Uint8Array): void {
  "use native";
  for (let i = 0, j = a.length - 1; i < j; i++, j--) {
    const t = a[i]!;
    a[i] = a[j]!;
    a[j] = t;
  }
}

// An element that does not exist reads as `undefined`, which stores 0.
export function copy(out: Uint8Array, src: Uint8Array): void {
  "use native";
  for (let i = 0; i < out.length; i++) out[i] = src[i]!;
}
