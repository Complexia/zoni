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

function next(a: Uint8Array): number {
  "use native";
  a[0]++;
  return a[0] ?? 0;
}

// The index is evaluated once, also when it writes (journal E35, review).
// @case indexOnce hex:00000000
// @case indexOnce hex:010203040506
// @case indexOnce hex:fe0203040506
export function indexOnce(a: Uint8Array): number {
  "use native";
  a[next(a)] += 1;
  a[next(a)]++;
  --a[next(a) & 3];
  a[next(a)] ^= next(a);
  a[next(a) + a.slice(next(a)).length] -= next(a);
  return a[0] ?? 0;
}
