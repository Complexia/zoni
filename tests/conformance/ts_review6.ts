// Regressions from the sixth adversarial review (number lowering with a
// difference-bound domain). Each function was miscompiled or rejected.

// `d = Math.max(d + 1, 10)` relates the new `d` to the old one; treating
// it as `d - d <= -1` made the branch look unreachable.
export function maxOfSelf(a: Uint8Array, flag: boolean): boolean {
  "use native"
  const n = Math.min(a.length, 3)
  let d = 2
  if (flag) {
    d = Math.max(d + 1, 10)
  }
  return n / d > 0.3
}

// @case maxOfSelf hex:01 true
// @case maxOfSelf hex:0102 true
// @case maxOfSelf hex:01 false

// Branches the analysis proves unreachable mention retyped locals; they
// were copied unrewritten, which made invalid Core.
export function dead1(a: Uint8Array): number {
  "use native"
  let i = 0
  if (i > 5) {
    i = i + 1
  }
  return i
}

export function dead2(a: Uint8Array): number {
  "use native"
  let s = 0
  const n = a.length
  for (let k = 0; k < n; k++) {
    if (k >= a.length) {
      s = s + 1
    }
    s = s + a[k]!
  }
  return s
}

export function dead3(a: Uint8Array): number {
  "use native"
  let i = a.length
  let j = i - 1
  if (j >= i) {
    j = j + 1
  }
  return j
}
