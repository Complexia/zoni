// expect: ZT0101
export function f(x: number): number {
  "use native"
  const g = (y: number) => y + x
  return x
}
