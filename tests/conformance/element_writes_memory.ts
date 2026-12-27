// Byte arrays as shared memory: calls that write between reads, copies, views
// and arrays that overlap (see element_writes.ts).
// c-only: JavaScript arrays may overlap, which Rust borrows cannot express

function bump(a: Uint8Array): number {
  "use native";
  a[0]++;
  return a[0] ?? 0;
}

// Left to right, with calls that write between reads.
export function order(a: Uint8Array): number {
  "use native";
  let r = a[0]! + bump(a) * 1000 + a[0]! * 1000000;
  a[bump(a) & 1] = bump(a);
  a[0] += bump(a);
  a[a[0]! & 3] ^= bump(a);
  r = r * 3 + (a[1] === bump(a) ? 1 : 0);
  return r;
}

function sum(a: Uint8Array): number {
  "use native";
  let s = 0;
  for (let i = 0; i < a.length; i++) s = (s * 2 + a[i]!) & 0xffff;
  return s;
}

// `slice` copies the bytes there are when it runs, after `bump` wrote.
// @case copyAfterWrite hex:0005060708
// @case copyAfterWrite hex:0105060708
// @case copyAfterWrite hex:ff05060708
// @case copyAfterWrite hex:fe05060708
export function copyAfterWrite(a: Uint8Array): number {
  "use native";
  return bump(a) ^ sum(a.slice()) ^ (sum(a.slice(bump(a))) << 8);
}

export function ownCopy(a: Uint8Array): number {
  "use native";
  const c = a.slice(1);
  c[0] = 200;
  a[2] = 7;
  return sum(c) ^ (sum(a) << 8);
}

// Views of one array are the same memory.
export function views(a: Uint8Array): number {
  "use native";
  const tail = a.subarray(1);
  const mid = a.subarray(2, 4);
  a[2] = 9;
  tail[2] = 8;
  mid[0]++;
  tail.subarray(1)[0] += 1;
  return a[2]! * 10000 + a[3]! * 100 + mid[1]!;
}

function shift(dst: Uint8Array, src: Uint8Array): number {
  "use native";
  let last = 0;
  for (let i = 0; i < src.length; i++) {
    dst[i] = src[i]! + 1;
    last = src[i] ?? 0;
  }
  return last;
}

// The callee's two arrays overlap: `dst[i]` is `src[i + 1]`.
export function overlap(a: Uint8Array): number {
  "use native";
  return shift(a.subarray(1), a) * 1000 + shift(a, a.subarray(1)) + shift(a, a);
}

export function conditional(a: Uint8Array, b: boolean): number {
  "use native";
  const x = b && bump(a) > 3 ? bump(a) : a[0] ?? 0;
  const y = b || bump(a) > 100;
  return y ? x : -x;
}

export function reassigned(a: Uint8Array, b: Uint8Array): void {
  "use native";
  let t = a;
  for (let i = 0; i < 4; i++) {
    t[i] = i + 1;
    t = i % 2 === 0 ? b : a;
  }
}

export function recurse(a: Uint8Array, n: number): number {
  "use native";
  if (!(n > 0 && n < 20)) return 0;
  a[n] = n;
  return recurse(a, n - 1) + a[n]!;
}

// The copy in an `if`'s condition is made before the branch is chosen.
export function copyInCondition(a: Uint8Array): number {
  "use native";
  if (sum(a.slice()) > 300) return 1;
  else if (sum(a.slice(1)) > bump(a)) return 2;
  return sum(a);
}

// The call on the left of `===` writes the element that the right side reads.
export function callThenRead(a: Uint8Array): number {
  "use native";
  return (bump(a) === a[0] ? 1 : 0) + (a[0] === bump(a) ? 2 : 0) + (bump(a) !== a[0] ? 4 : 0);
}
