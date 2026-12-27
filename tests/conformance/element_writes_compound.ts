// Compound assignments, `++` and `--` on byte array elements, and assignments
// within the index (see element_writes.ts).
// c-only: JavaScript arrays may overlap, which Rust borrows cannot express

// @numbers compound 0 1 2 3 7 -1 0.5 255 256 300 -300 NaN
export function compound(a: Uint8Array, i: number, v: number): number {
  "use native";
  a[i] += v;
  a[i] ^= 0x5a;
  a[i + 1] |= v;
  a[i + 1] -= 3;
  a[0] <<= 1;
  a[1] >>= 1;
  a[i]++;
  a[0]--;
  --a[1];
  return a[i] ?? -1;
}

export function compoundFloat(a: Uint8Array): void {
  "use native";
  a[0] *= 1.5;
  a[1] /= 3;
  a[2] %= 7;
  a[3] >>>= 1;
  a[4] &= 0x0f;
  a[5] *= -1;
}

export function scale(a: Uint8Array, v: number): void {
  "use native";
  a[0] *= v;
}

// The index `pos++` is evaluated once, before the value.
export function append(out: Uint8Array, v: number): number {
  "use native";
  let pos = 0;
  out[pos++] = v >>> 24;
  out[pos++] = v >>> 16;
  out[pos++] = pos;
  out[pos--] = pos;
  out[++pos] = pos;
  out[--pos] ^= pos + 1;
  out[pos++] += pos;
  return pos;
}
