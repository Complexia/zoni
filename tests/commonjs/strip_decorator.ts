// expect: ZT0001
// message: a decorator
// node: Invalid or unexpected token
// V8 cannot run a decorator after stripping.
declare function dec(c: unknown): void
@dec class C {}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
