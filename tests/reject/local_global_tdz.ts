// expect: ZT0203
// `const Math` hides the global in the whole block, so `Math.abs` reads it
// before its declaration: a ReferenceError in JavaScript.
export function m(x: number): number {
  "use native"
  const a = Math.abs(x)
  const Math = 5
  return a + Math
}
