// expect: ZT0001
// `eval` and `arguments` cannot be bound in strict mode code.
export function f(eval: number): number {
  "use native"
  return eval + 1
}
