// expect: ZT0001
export function f(x: number): number {
  "use native"
  const arguments = 2
  return arguments + x
}
