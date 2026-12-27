// Number::toString of powers of two: doubles lie twice as close below one as
// above, so the shortest digits are not always the nearest ones of that
// length (5.960464477539063e-8 for 2^-24).
// @numbers halve 1 3 10 24 25 44 53 60 77 100 149 200 256 511 800 1022 1060 1074
export function halve(n: number): number {
  "use native"
  let x = 1
  for (let i = 0; i < n && i < 1100; i++) x = x / 2
  return x
}

// @numbers double 1 10 24 53 54 60 63 64 69 70 77 89 100 149 200 256 511 800 1023 1024
export function double(n: number): number {
  "use native"
  let x = 1
  for (let i = 0; i < n && i < 1100; i++) x = x * 2
  return x
}
