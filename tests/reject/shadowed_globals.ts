// expect: ZT0201
// A top-level declaration hides the global of the same name: `Math.floor`
// here is this module's function, so `f(1.5)` is 10 in JavaScript. Zoni
// used to translate the builtin `Math.floor` and `Number.MAX_SAFE_INTEGER`
// and return 9007199254740992.
const Math = { floor: (x: number): number => 7 }
const Number = { MAX_SAFE_INTEGER: 3 }

export function f(x: number): number {
  "use native"
  return Math.floor(x) + Number.MAX_SAFE_INTEGER
}
